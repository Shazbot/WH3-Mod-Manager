//! The file actions on the user's mods (T9e): copy to data, symbolic links in data, clean data, delete, backup, fake
//! update, and the custom folder copy and sync. Both shells use this; Electron's handlers only call the commands.
//!
//! Each action takes the game, its folders and main's mod list in ONE state read and then works from that snapshot,
//! with no lock held across file work. A path from the renderer only picks an entry of main's own list (or of a fresh
//! listing); the file that is read, overwritten or removed is that entry's. The removals are the checked ones of
//! `mod_files.rs`: a link goes as a link, never its target.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use whmm_core::json::{Json, JsonObject};
use whmm_core::pack::{PackIndex, ReadAt};

use super::scan::{is_workshop, scan_source_from, text};
use super::state::AppState;
use super::{folders, log::local_time, log::now_ms};
use crate::launch_packs;
use crate::mod_file_actions;
use crate::mod_files::{self, ModFilesResult, RemoveDataEntryArgs, RemoveFolderArgs, RemoveUserPackArgs};

const COPY_TO_DATA: &str = "Copy to Data";
const SYMLINK: &str = "Create symbolic links in Data";
const CLEAN_DATA: &str = "Clean Data";
const CLEAN_LINKS: &str = "Clean symbolic links in Data";
const NOT_LISTED: &str = "the mod is not in the current mod list";
/// libuv's pool of 4 threads: how many copies of a batch run at once.
const COPY_CONCURRENCY: u32 = 4;
/// How many kept packs Clean Data's toast names.
const KEPT_IN_TOAST: usize = 5;
/// The entry a fake update adds, so Steam sees a changed pack.
const FAKE_UPDATE_ENTRY: &str = "whmm_update.txt";

/// Why Clean Data keeps the data pack `data`, whose name is also at `outside`, or `None` if removing it loses nothing:
/// it is not newer than the newest of those copies, or it has that copy's bytes. A name outside that leads to the data pack itself is no copy. Times and bytes are read from disk, and
/// a link in data counts as the file it points at. What cannot be read keeps the pack.
fn kept_in_data(data: &Path, outside: &[String]) -> Option<String> {
    let modified = |path: &Path| {
        std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .map_err(|error| format!("the last-write time of {} could not be read: {error}", path.display()))
    };
    let reason = || -> Result<Option<String>, String> {
        // A mod folder that is a junction to data (or a link in it to this pack) lists the only copy a second time.
        if !std::fs::symlink_metadata(data).is_ok_and(|entry| entry.file_type().is_symlink()) {
            let real = std::fs::canonicalize(data).ok();
            let same = |path: &&String| real.is_some() && std::fs::canonicalize(path).ok() == real;
            if let Some(path) = outside.iter().find(same) {
                return Ok(Some(format!("{path} is the same file, not a second copy")));
            }
        }
        let in_data = modified(data)?;
        let mut copies = Vec::new();
        for path in outside {
            copies.push((modified(Path::new(path))?, path));
        }
        let Some(newest) = copies.iter().map(|(time, _)| *time).max() else {
            return Ok(Some("there is no copy outside data".to_owned()));
        };
        if in_data <= newest {
            return Ok(None);
        }
        let mut compared = "";
        for (_, path) in copies.iter().filter(|(time, _)| *time == newest) {
            let same = same_content(data, Path::new(path.as_str()))
                .map_err(|error| format!("its content could not be compared with {path}: {error}"))?;
            if same {
                return Ok(None);
            }
            compared = path;
        }
        Ok(Some(format!(
            "it is newer ({}) than {compared} ({}) and its content differs",
            date(in_data),
            date(newest)
        )))
    };
    reason().unwrap_or_else(Some)
}

/// `YYYY-MM-DD HH:MM:SS`, local time.
fn date(time: std::time::SystemTime) -> String {
    let unix_ms = match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(after) => after.as_millis() as i64,
        Err(before) => -(before.duration().as_millis() as i64),
    };
    let at = local_time(unix_ms);
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", at.year, at.month, at.day, at.hour, at.minute, at.second)
}

/// The sizes first, then the bytes in blocks.
fn same_content(left: &Path, right: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    let (mut left, mut right) = (File::open(left)?, File::open(right)?);
    let size = left.metadata()?.len();
    if size != right.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    let mut done = 0;
    while done < size {
        let step = (size - done).min(a.len() as u64) as usize;
        left.read_exact(&mut a[..step])?;
        right.read_exact(&mut b[..step])?;
        if a[..step] != b[..step] {
            return Ok(false);
        }
        done += step as u64;
    }
    Ok(true)
}

/// The current game, its folders and main's mod list, read together.
struct Snapshot {
    game: String,
    folders: JsonObject,
    mods: Vec<Json>,
}

impl Snapshot {
    fn folder(&self, key: &str) -> String {
        text(self.folders.get(key))
    }

    /// `findListedPack`: the listed, not deleted mod with this pack path.
    fn listed_pack(&self, path: &str) -> Option<&JsonObject> {
        let key = mod_files::compare_key(path)?;
        self.mods.iter().find_map(|listed| {
            let Json::Obj(listed) = listed else { return None };
            let deleted = matches!(listed.get("isDeleted"), Some(Json::Bool(true)));
            (!deleted && mod_files::compare_key(&text(listed.get("path"))).as_ref() == Some(&key)).then_some(listed)
        })
    }
}

fn number(mod_: &JsonObject, key: &str) -> Option<f64> {
    match mod_.get(key) {
        Some(Json::Num(number)) => Some(*number),
        _ => None,
    }
}

fn flag(mod_: &JsonObject, key: &str) -> bool {
    matches!(mod_.get(key), Some(Json::Bool(true)))
}

/// `getModSourceId`.
fn source_id(mod_: &JsonObject) -> String {
    let own = text(mod_.get("sourceId"));
    if !own.is_empty() {
        own
    } else if flag(mod_, "isInData") {
        "data".to_owned()
    } else {
        "workshop".to_owned()
    }
}

struct SyncItem<'a> {
    workshop: &'a JsonObject,
    custom: Option<&'a JsonObject>,
}

/// `getWorkshopModSyncItems`: the newest Workshop copy of each name against the copies in the custom folder; a name
/// with no custom copy is added only when it is enabled.
fn sync_items<'a>(mods: &'a [JsonObject], custom_source: &str, enabled: &[String]) -> Vec<SyncItem<'a>> {
    let changed = |mod_: &JsonObject| number(mod_, "lastChangedLocal");
    let mut order: Vec<&JsonObject> = Vec::new();
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut custom: HashMap<String, Vec<&JsonObject>> = HashMap::new();
    for mod_ in mods {
        let name = text(mod_.get("name"));
        if is_workshop(mod_) {
            match by_name.get(&name) {
                None => {
                    by_name.insert(name, order.len());
                    order.push(mod_);
                }
                Some(&at) => {
                    if changed(mod_).unwrap_or(f64::NEG_INFINITY) > changed(order[at]).unwrap_or(f64::NEG_INFINITY) {
                        order[at] = mod_;
                    }
                }
            }
        } else if source_id(mod_) == custom_source {
            custom.entry(name).or_default().push(mod_);
        }
    }
    let mut items = Vec::new();
    for workshop in order {
        let name = text(workshop.get("name"));
        match custom.get(&name) {
            None => {
                if enabled.contains(&name) {
                    items.push(SyncItem { workshop, custom: None });
                }
            }
            Some(copies) => {
                for &copy in copies {
                    let newer = match (changed(workshop), changed(copy)) {
                        (Some(source), Some(own)) => source > own,
                        _ => true,
                    };
                    if newer {
                        items.push(SyncItem { workshop, custom: Some(copy) });
                    }
                }
            }
        }
    }
    items
}

/// `path.parse` of a file name: the stem and the extension with its dot.
fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name, ""),
    }
}

/// The thumbnail copy of a mod: its image and the file name beside the pack `pack_name`, for a png or jpg that exists.
fn thumbnail_of(mod_: &JsonObject, pack_name: &str) -> Option<(String, String)> {
    let image = text(mod_.get("imgPath"));
    if image.is_empty() || std::fs::metadata(&image).is_err() {
        return None;
    }
    let extension = split_name(&mod_files::base_name(&image)).1.to_lowercase();
    (extension == ".png" || extension == ".jpg").then(|| (image, format!("{}{extension}", split_name(pack_name).0)))
}

fn failed_entry(path: &str, error: &str) -> Json {
    object([("path", path.into()), ("error", error.into())])
}

fn object<const N: usize>(entries: [(&str, Json); N]) -> Json {
    Json::Obj(entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
}

fn strings(values: &[String]) -> Json {
    Json::Arr(values.iter().map(|value| Json::from(value.as_str())).collect())
}

fn failure_answer(error: &str) -> Json {
    object([("success", Json::Bool(false)), ("error", error.into())])
}

/// A version 4 UUID; `RandomState` is seeded randomly, which is all an id of a folder entry or a marker needs.
fn random_u64() -> u64 {
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

fn random_uuid() -> String {
    let (high, low) = (random_u64(), random_u64());
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        high >> 32,
        (high >> 16) & 0xffff,
        high & 0x0fff,
        0x8000 | ((low >> 48) & 0x3fff),
        low & 0xffff_ffff_ffff
    )
}

fn random_hex(length: usize) -> Vec<u8> {
    let mut out = String::new();
    while out.len() < length {
        out.push_str(&format!("{:016x}", random_u64()));
    }
    out.truncate(length);
    out.into_bytes()
}

/// `dd-MM-yyyy-HH-mm`, local time.
fn backup_stamp() -> String {
    let at = local_time(now_ms());
    format!("{:02}-{:02}-{:04}-{:02}-{:02}", at.day, at.month, at.year, at.hour, at.minute)
}

/// `<folder of the pack>\whmm_backups` and the stamped name of a copy of `name` in it.
fn backup_paths(pack: &str, name: &str, stamp: &str) -> (PathBuf, PathBuf) {
    let folder = Path::new(pack).parent().unwrap_or(Path::new(pack)).join("whmm_backups");
    let (stem, extension) = split_name(name);
    let file = folder.join(format!("{stem}-{stamp}{extension}"));
    (folder, file)
}

fn read_index(path: &Path) -> Result<PackIndex, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    let mut signature = [0u8; 4];
    let _ = ReadAt::read_at(&file, &mut signature, 0);
    launch_packs::read_index(&file, size, path, &signature)
}

/// Writes `target` as `source` plus the marker entry and reads it back before it may be trusted.
fn write_fake_update(source: &Path, target: &Path) -> Result<(), String> {
    let index = read_index(source).map_err(|error| format!("Fake update failed: {error}"))?;
    if index.entries.is_empty() {
        return Err(format!("Fake update failed: could not read any files from {}", source.display()));
    }
    let mut expected: HashSet<String> = index.entries.iter().map(|entry| entry.name.clone()).collect();
    expected.insert(FAKE_UPDATE_ENTRY.to_owned());
    drop(index);
    let marker = vec![(FAKE_UPDATE_ENTRY.to_owned(), random_hex(100), None)];
    launch_packs::write_durable_copy_pack(source, target, marker).map_err(|error| error.message)?;
    verify_copy(target, &expected)
}

/// The written copy must list exactly `expected` and hold all their data.
fn verify_copy(target: &Path, expected: &HashSet<String>) -> Result<(), String> {
    let written = read_index(target).ok();
    let found = written.as_ref().map_or(0, |index| index.entries.len());
    let complete = written.as_ref().is_some_and(|index| {
        let names: HashSet<&str> = index.entries.iter().map(|entry| entry.name.as_str()).collect();
        let size = std::fs::metadata(target).map_or(0, |metadata| metadata.len());
        index.entries.len() == expected.len()
            && expected.iter().all(|name| names.contains(name.as_str()))
            // The index can be complete while the data behind it was cut short.
            && index.entries.iter().all(|entry| entry.start_pos + u64::from(entry.file_size) <= size)
    });
    if !complete {
        return Err(format!(
            "Fake update failed: {} was not written completely (expected {} files, found {found})",
            target.display(),
            expected.len()
        ));
    }
    Ok(())
}

/// Backs the pack up, writes the changed copy beside the backup and only then renames it over the mod (one atomic step).
/// A failure leaves the mod as it was, removes the half-made copy and keeps the backup.
fn fake_update_files(pack: &Path, name: &str, stamp: &str, replace: impl Fn(&Path, &Path) -> std::io::Result<()>) -> Result<(), String> {
    let (folder, backup) = backup_paths(&pack.to_string_lossy(), name, stamp);
    let (stem, extension) = split_name(name);
    let upload = folder.join(format!("{stem}-NEW-{stamp}{extension}"));
    mod_file_actions::create_directory(&folder)?;
    mod_file_actions::copy_file(pack, &backup)?;
    let result = write_fake_update(pack, &upload)
        .and_then(|()| replace(&upload, pack).map_err(|error| mod_file_actions::node_error(&error, "rename", &[&upload, pack])));
    if let Err(error) = result {
        // If the mod is gone anyway, the checked copy is the only new one left.
        if std::fs::metadata(pack).is_err() {
            return Err(format!(
                "Replacing {} failed and the mod is gone from its folder. The updated copy was kept at {} and the backup is at {}. ({error})",
                pack.display(),
                upload.display(),
                backup.display()
            ));
        }
        mod_file_actions::remove_file(&upload);
        return Err(error);
    }
    Ok(())
}

impl AppState {
    fn action_snapshot(&self) -> Snapshot {
        self.read(|inner| {
            let game = inner.current_game_name().to_owned();
            let folders = inner
                .fields
                .get("gamesToGameFolderPaths")
                .and_then(|all| all.get(&game))
                .and_then(Json::as_obj)
                .cloned()
                .unwrap_or_default();
            let mods = inner.fields.get("allMods").and_then(Json::as_arr).cloned().unwrap_or_default();
            Snapshot { game, folders, mods }
        })
    }

    /// `getMods` for the snapshot's game and folders: a fresh listing from disk, not published.
    async fn action_listing(self: &Arc<Self>, snapshot: &mut Snapshot) -> Result<Vec<JsonObject>, String> {
        if snapshot.folder("contentFolder").is_empty() {
            self.get_folder_paths(&snapshot.game).await;
            snapshot.folders = self.folders_of(&snapshot.game);
        }
        let source = scan_source_from(&snapshot.game, &snapshot.folders);
        Ok(self.build_mods(&source).await?.mods)
    }

    fn report_failures(&self, operation: &str, failures: &[String]) {
        if failures.is_empty() {
            return;
        }
        for failure in failures {
            self.send_to_main("handleLog", &format!("{operation} failed: {failure}"));
        }
        self.workshop_toast("warning", vec![format!("{operation} failed for {} file(s).", failures.len())]);
    }

    /// `copyToData`: the listed packs outside data (all, or those of `paths`) into `<game>\data`, replacing what is there.
    pub(crate) async fn copy_to_data(self: &Arc<Self>, paths: Option<Vec<String>>) {
        let mut snapshot = self.action_snapshot();
        let game_path = snapshot.folder("gamePath");
        if game_path.is_empty() {
            return;
        }
        let mods = match self.action_listing(&mut snapshot).await {
            Ok(mods) => mods,
            Err(error) => return self.report_failures(COPY_TO_DATA, &[error]),
        };
        let mut items = Vec::new();
        for mod_ in mods.iter().filter(|mod_| !flag(mod_, "isInData")) {
            let (path, name) = (text(mod_.get("path")), text(mod_.get("name")));
            if paths.as_ref().is_some_and(|wanted| !wanted.contains(&path)) {
                continue;
            }
            self.send_to_main("handleLog", &format!("COPYING {path} to {game_path}\\data\\{name}"));
            items.push((PathBuf::from(&path), PathBuf::from(folders::node_join(&[&game_path, "data", &name]))));
        }
        match tokio::task::spawn_blocking(move || mod_file_actions::copy_files(&items, COPY_CONCURRENCY)).await {
            Ok(failures) => self.report_failures(COPY_TO_DATA, &failures),
            Err(error) => self.report_failures(COPY_TO_DATA, &[error.to_string()]),
        }
    }

    /// `copyToDataAsSymbolicLink`: a link in `<game>\data` per pack; an existing destination is never replaced.
    pub(crate) async fn copy_to_data_as_symbolic_link(self: &Arc<Self>, paths: Option<Vec<String>>) {
        let mut snapshot = self.action_snapshot();
        let scope = self.capture_scope();
        let mods = match self.action_listing(&mut snapshot).await {
            Ok(mods) => mods,
            Err(error) => return self.report_failures(SYMLINK, &[error]),
        };
        let game_path = snapshot.folder("gamePath");
        if game_path.is_empty() {
            return;
        }
        let mut links = Vec::new();
        for mod_ in mods.iter().filter(|mod_| !flag(mod_, "isInData")) {
            let (path, name) = (text(mod_.get("path")), text(mod_.get("name")));
            if paths.as_ref().is_some_and(|wanted| !wanted.contains(&path)) {
                continue;
            }
            self.send_to_main("handleLog", &format!("CREATING SYMLINK of {path} to {game_path}\\data\\{name}"));
            links.push((PathBuf::from(&path), folders::node_join(&[&game_path, "data", &name])));
        }
        let made = tokio::task::spawn_blocking(move || {
            let mut made = Vec::new();
            let mut failures = Vec::new();
            for (target, link) in links {
                match mod_file_actions::symlink(&target, Path::new(&link)) {
                    Ok(()) => made.push(link),
                    Err(error) => failures.push(error),
                }
            }
            (made, failures)
        })
        .await;
        let (made, failures) = made.unwrap_or_else(|error| (Vec::new(), vec![error.to_string()]));
        self.report_failures(SYMLINK, &failures);
        // The data watcher should see them too, but watching can miss symlinks.
        for link in made {
            self.pack_found(&link, false, &scope).await;
        }
    }

    /// `copyModToData`: one pack of main's list into the data folder.
    pub(crate) async fn copy_mod_to_data(self: &Arc<Self>, path: String) {
        let snapshot = self.action_snapshot();
        let data = snapshot.folder("dataFolder");
        if data.is_empty() {
            return;
        }
        let Some(listed) = snapshot.listed_pack(&path) else {
            return self.report_refused(COPY_TO_DATA, &mod_files::base_name(&path), NOT_LISTED);
        };
        let source = PathBuf::from(text(listed.get("path")));
        let destination = PathBuf::from(folders::node_join(&[&data, &text(listed.get("name"))]));
        let copied = tokio::task::spawn_blocking(move || mod_file_actions::copy_file(&source, &destination)).await;
        if let Some(error) = copied.map_or_else(|error| Some(error.to_string()), Result::err) {
            self.report_failures(COPY_TO_DATA, &[error]);
        }
    }

    /// The checked removal of one data entry; the failure text is `name: reason`.
    async fn remove_from_data(&self, snapshot: &Snapshot, path: &str, name: &str, allow_modding: bool) -> Result<(), String> {
        let args = RemoveDataEntryArgs {
            roots: self.delete_roots_of(&snapshot.folders),
            path_units: path.encode_utf16().collect(),
            allow_modding,
        };
        match tokio::task::spawn_blocking(move || mod_files::remove_data_entry(&args)).await {
            Ok(Ok(ModFilesResult::Removed)) => Ok(()),
            Ok(Ok(ModFilesResult::Refused { reason })) => Err(format!("{name}: {reason}")),
            Ok(Err(error)) => Err(error.to_string()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// `cleanData`: removes the data packs (not those in `data\modding`) whose name is also listed outside data, except
    /// those [`kept_in_data`] holds back, then `<game>\whmm_overwrites`.
    pub(crate) async fn clean_data(self: &Arc<Self>) {
        let mut snapshot = self.action_snapshot();
        match self.action_listing(&mut snapshot).await {
            Ok(mods) => {
                for mod_ in mods.iter().filter(|mod_| flag(mod_, "isInData")) {
                    self.send_to_main("handleLog", &format!("is in data {}", text(mod_.get("name"))));
                }
                let mut outside: HashMap<String, Vec<String>> = HashMap::new();
                for mod_ in mods.iter().filter(|mod_| !flag(mod_, "isInData")) {
                    outside.entry(text(mod_.get("name"))).or_default().push(text(mod_.get("path")));
                }
                let doubled: Vec<(String, String)> = mods
                    .iter()
                    .filter(|mod_| flag(mod_, "isInData") && !flag(mod_, "isInModding") && outside.contains_key(&text(mod_.get("name"))))
                    .map(|mod_| (text(mod_.get("path")), text(mod_.get("name"))))
                    .collect();
                let mut failures = Vec::new();
                let mut kept = Vec::new();
                for (path, name) in &doubled {
                    let (data, copies) = (PathBuf::from(path), outside[name].clone());
                    // Looked at right before the removal; only a newer pack is read.
                    match tokio::task::spawn_blocking(move || kept_in_data(&data, &copies)).await {
                        Ok(Some(reason)) => {
                            self.workshop_log(format!("{CLEAN_DATA} kept {path}: {reason}"));
                            kept.push(name.as_str());
                        }
                        Ok(None) => {
                            self.send_to_main("handleLog", &format!("DELETING {path}"));
                            if let Err(error) = self.remove_from_data(&snapshot, path, name, false).await {
                                failures.push(error);
                            }
                        }
                        Err(error) => failures.push(format!("{name}: {error}")),
                    }
                }
                self.report_failures(CLEAN_DATA, &failures);
                if !kept.is_empty() {
                    let more = kept.len().saturating_sub(KEPT_IN_TOAST);
                    let more = if more == 0 { String::new() } else { format!(" and {more} more") };
                    let names = kept[..kept.len().min(KEPT_IN_TOAST)].join(", ");
                    let message = format!("{CLEAN_DATA} kept {} pack(s) in data that are newer or could not be checked: {names}{more}", kept.len());
                    self.workshop_toast("warning", vec![message]);
                }
            }
            Err(error) => self.report_failures(CLEAN_DATA, &[error]),
        }
        let game_path = snapshot.folder("gamePath");
        if game_path.is_empty() {
            return;
        }
        let overwrites = folders::node_join(&[&game_path, "whmm_overwrites"]);
        let roots = self.delete_roots_of(&snapshot.folders);
        let cleared = tokio::task::spawn_blocking(move || {
            if std::fs::metadata(&overwrites).is_err() {
                return Ok(None);
            }
            log::info!("DELETING whmm_overwrites directory: {overwrites}");
            let args = RemoveFolderArgs { path_units: overwrites.encode_utf16().collect() };
            mod_files::remove_helper_folder_protecting(&args, Some(&roots)).map(Some)
        })
        .await;
        match cleared {
            Ok(Ok(Some(ModFilesResult::Removed))) => log::info!("Successfully cleared whmm_overwrites"),
            Ok(Ok(Some(ModFilesResult::Refused { reason }))) => self.report_refused(CLEAN_DATA, "whmm_overwrites", &reason),
            Ok(Err(error)) => log::warn!("Error clearing whmm_overwrites: {error}"),
            Ok(Ok(None)) | Err(_) => {}
        }
    }

    /// `cleanSymbolicLinksInData`: removes the links listed in data and `data\modding`, never what they point at.
    pub(crate) async fn clean_symbolic_links_in_data(self: &Arc<Self>) {
        let mut snapshot = self.action_snapshot();
        let scope = self.capture_scope();
        let mods = match self.action_listing(&mut snapshot).await {
            Ok(mods) => mods,
            Err(error) => return self.report_failures(CLEAN_LINKS, &[error]),
        };
        let links: Vec<(String, String)> = mods
            .iter()
            .filter(|mod_| flag(mod_, "isInData") && flag(mod_, "isSymbolicLink"))
            .map(|mod_| (text(mod_.get("path")), text(mod_.get("name"))))
            .collect();
        for (path, _) in &links {
            self.send_to_main("handleLog", &format!("DELETING SYMLINK {path}"));
        }
        let mut removed = Vec::new();
        let mut failures = Vec::new();
        for (path, name) in &links {
            match self.remove_from_data(&snapshot, path, name, true).await {
                Ok(()) => removed.push(path),
                Err(error) => failures.push(error),
            }
        }
        self.report_failures(CLEAN_LINKS, &failures);
        for path in removed {
            self.pack_deleted(path, false, &scope).await;
        }
    }

    /// `deletePack`: the checked delete of a listed pack in data or `data\modding`.
    pub(crate) async fn delete_pack(self: &Arc<Self>, path: String) {
        let snapshot = self.action_snapshot();
        let subject = mod_files::base_name(&path);
        let Some(listed) = snapshot.listed_pack(&path) else {
            return self.report_refused("Delete Mod", &subject, NOT_LISTED);
        };
        let args = RemoveUserPackArgs {
            roots: self.delete_roots_of(&snapshot.folders),
            path_units: text(listed.get("path")).encode_utf16().collect(),
            size: number(listed, "size").filter(|size| *size >= 0.0),
            last_changed_local: number(listed, "lastChangedLocal"),
        };
        match tokio::task::spawn_blocking(move || mod_files::remove_user_pack(&args)).await {
            Ok(Ok(ModFilesResult::Removed)) => {}
            Ok(Ok(ModFilesResult::Refused { reason })) => self.report_refused("Delete Mod", &subject, &reason),
            Ok(Err(error)) => log::warn!("Delete Mod failed for {subject}: {error}"),
            Err(error) => log::warn!("Delete Mod failed for {subject}: {error}"),
        }
    }

    /// `fakeUpdatePack` (`replace` true) and `makePackBackup`: a copy in `whmm_backups` beside the listed pack, and for
    /// the fake update the pack with a marker entry renamed over the mod. Failures only reach the log file, as before.
    pub(crate) async fn back_up_pack(self: &Arc<Self>, path: String, name: String, fake_update: bool) {
        let operation = if fake_update { "Fake update" } else { "Make backup" };
        let snapshot = self.action_snapshot();
        let Some(listed) = snapshot.listed_pack(&path) else {
            return self.report_refused(operation, &name, NOT_LISTED);
        };
        let pack = text(listed.get("path"));
        let name = text(listed.get("name"));
        let done = tokio::task::spawn_blocking(move || {
            let stamp = backup_stamp();
            if fake_update {
                fake_update_files(Path::new(&pack), &name, &stamp, |from, to| std::fs::rename(from, to))
            } else {
                let (folder, backup) = backup_paths(&pack, &name, &stamp);
                mod_file_actions::create_directory(&folder)?;
                mod_file_actions::copy_file(Path::new(&pack), &backup)
            }
        })
        .await;
        if let Some(error) = done.map_or_else(|error| Some(error.to_string()), Result::err) {
            log::warn!("{operation}: {error}");
        }
    }

    /// `copyModsToNewCustomFolder`: the listed packs (and png/jpg thumbnails) into a folder that then becomes a custom
    /// mod source. A pack name that exists there needs `overwrite`.
    pub(crate) async fn copy_mods_to_new_custom_folder(
        self: &Arc<Self>,
        destination: String,
        mod_paths: Vec<String>,
        overwrite: bool,
    ) -> Json {
        if mod_paths.is_empty() {
            return failure_answer("No mods selected.");
        }
        let snapshot = self.action_snapshot();
        let id = format!("custom-{}", random_uuid());
        let mut folders = snapshot.folders.get("customModFolders").and_then(Json::as_arr).cloned().unwrap_or_default();
        folders.push(object([("id", id.as_str().into()), ("path", destination.as_str().into())]));
        if let Some(error) = self.validate_custom_mod_folders(&snapshot.game, &folders) {
            return failure_answer(&error);
        }
        // The dialog only answers absolute paths; anything else would be read against the process's own folder.
        if !Path::new(&destination).is_absolute() {
            return failure_answer(&format!("Folder does not exist: {destination}"));
        }

        let mut failed = Vec::new();
        let mut sources = Vec::new();
        for path in &mod_paths {
            match snapshot.listed_pack(path) {
                Some(listed) => sources.push(listed.clone()),
                None => failed.push(failed_entry(path, "Mod is no longer in the current mod list.")),
            }
        }
        if sources.is_empty() {
            return object([
                ("success", Json::Bool(false)),
                ("error", "No mods could be copied.".into()),
                ("failed", Json::Arr(failed)),
            ]);
        }

        let folder = destination.clone();
        let work = tokio::task::spawn_blocking(move || {
            let names: Vec<String> = sources.iter().map(|mod_| mod_files::base_name(&text(mod_.get("path")))).collect();
            let target = |name: &str| PathBuf::from(folders::node_join(&[&folder, name]));
            let conflicts: Vec<String> =
                names.iter().filter(|name| std::fs::metadata(target(name)).is_ok()).cloned().collect();
            if !conflicts.is_empty() && !overwrite {
                return (Vec::new(), failed, conflicts);
            }
            let mut copied = Vec::new();
            for (mod_, name) in sources.iter().zip(names) {
                let path = text(mod_.get("path"));
                if let Err(error) = mod_file_actions::copy_file(Path::new(&path), &target(&name)) {
                    failed.push(failed_entry(&path, &error));
                    continue;
                }
                if let Some((image, thumbnail)) = thumbnail_of(mod_, &name) {
                    if let Err(error) = mod_file_actions::copy_file(Path::new(&image), &target(&thumbnail)) {
                        failed.push(failed_entry(&image, &error));
                    }
                }
                copied.push(name);
            }
            (copied, failed, Vec::new())
        })
        .await;
        let (copied, failed, conflicts) = match work {
            Ok(work) => work,
            Err(error) => return failure_answer(&error.to_string()),
        };
        if !conflicts.is_empty() && !overwrite {
            return object([
                ("success", Json::Bool(false)),
                ("requiresConfirmation", Json::Bool(true)),
                ("conflicts", strings(&conflicts)),
            ]);
        }
        if copied.is_empty() {
            return object([
                ("success", Json::Bool(false)),
                ("error", "No mods could be copied.".into()),
                ("failed", Json::Arr(failed)),
            ]);
        }
        let folder_paths = self.add_custom_mod_folder(&snapshot.game, &id, &destination);
        self.scan_mods(None).await;
        object([
            ("success", Json::Bool(true)),
            ("copied", strings(&copied)),
            ("failed", Json::Arr(failed)),
            ("folderPaths", folder_paths),
        ])
    }

    /// `syncWorkshopModsToCustomFolder`: newer Workshop packs over their copies in a configured custom folder, and the
    /// enabled ones it has no copy of yet.
    pub(crate) async fn sync_workshop_mods_to_custom_folder(self: &Arc<Self>, source_id: String, enabled: Vec<String>) -> Json {
        let mut snapshot = self.action_snapshot();
        let folder = snapshot
            .folders
            .get("customModFolders")
            .and_then(Json::as_arr)
            .and_then(|folders| folders.iter().find(|folder| text(folder.get("id")) == source_id))
            .map(|folder| text(folder.get("path")));
        let Some(folder) = folder else { return failure_answer("Custom mod folder not found.") };
        match std::fs::metadata(&folder) {
            Ok(metadata) if metadata.is_file() => return failure_answer("Custom mod folder is not a directory."),
            Ok(metadata) if metadata.is_dir() => {}
            _ => return failure_answer("Custom mod folder does not exist."),
        }
        let mods = match self.action_listing(&mut snapshot).await {
            Ok(mods) => mods,
            Err(error) => return failure_answer(&error),
        };
        let work = tokio::task::spawn_blocking(move || {
            let (mut updated, mut added, mut failed) = (Vec::new(), Vec::new(), Vec::new());
            for item in sync_items(&mods, &source_id, &enabled) {
                let name = text(item.workshop.get("name"));
                let source = text(item.workshop.get("path"));
                let destination = item
                    .custom
                    .map(|mod_| text(mod_.get("path")))
                    .unwrap_or_else(|| folders::node_join(&[&folder, &name]));
                let destination = PathBuf::from(destination);
                if let Err(error) = mod_file_actions::copy_file(Path::new(&source), &destination) {
                    failed.push(failed_entry(&source, &error));
                    continue;
                }
                if item.custom.is_some() { updated.push(name) } else { added.push(name) }
                let pack_name = mod_files::base_name(&destination.to_string_lossy());
                if let Some((image, thumbnail)) = thumbnail_of(item.workshop, &pack_name) {
                    let beside = destination.parent().map(|parent| parent.join(thumbnail));
                    if let Some(Err(error)) = beside.map(|beside| mod_file_actions::copy_file(Path::new(&image), &beside)) {
                        failed.push(failed_entry(&image, &error));
                    }
                }
            }
            (updated, added, failed)
        })
        .await;
        let (updated, added, failed) = match work {
            Ok(work) => work,
            Err(error) => return failure_answer(&error.to_string()),
        };
        if !updated.is_empty() || !added.is_empty() {
            self.scan_mods(None).await;
        }
        object([
            ("success", Json::Bool(true)),
            ("updated", strings(&updated)),
            ("added", strings(&added)),
            ("failed", Json::Arr(failed)),
        ])
    }
}

#[cfg(test)]
#[path = "mod_actions_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "mod_actions_flow_tests.rs"]
mod flow_tests;
