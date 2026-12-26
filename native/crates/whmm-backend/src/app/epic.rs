//! Epic Games Store installs (Windows): which store a game's folders belong to, the extra `<game>\mods` mod source, and
//! finding the installs and the base game's `AppName` in the Epic launcher's data. The parsing is pure; the functions
//! that read the disk take the `ProgramData` folder so tests use their own. The launch handoff is `launch_epic.rs`.
use std::path::{Path, PathBuf};

use serde_json::Value;
use whmm_core::json::{Json, JsonObject};

use super::folders::node_join;
use super::games::{self, GameInfo};

/// The implicit mod source of an Epic game: `<game>\mods`. Listed like a custom folder, but not configured or removable.
pub const MODS_SOURCE_ID: &str = "epicMods";
pub const STORE_EPIC: &str = "epic";
pub const STORE_STEAM: &str = "steam";

fn text(paths: &JsonObject, key: &str) -> String {
    paths.get(key).and_then(Json::as_str).unwrap_or_default().to_owned()
}

fn custom_folders(paths: &JsonObject) -> &[Json] {
    paths.get("customModFolders").and_then(Json::as_arr).map(Vec::as_slice).unwrap_or_default()
}

/// `store` of a game's folder paths; a missing one means Steam.
pub fn is_epic(paths: &JsonObject) -> bool {
    paths.get("store").and_then(Json::as_str) == Some(STORE_EPIC)
}

/// The shared readiness rule (`areGameFoldersConfigured` in `gameFolderPaths.ts`): the game and data folders are known,
/// and so is the content folder, which an Epic game does not have.
pub fn folders_are_configured(paths: &JsonObject) -> bool {
    !text(paths, "gamePath").is_empty() && !text(paths, "dataFolder").is_empty() && (is_epic(paths) || !text(paths, "contentFolder").is_empty())
}

/// `<game>\mods` of an Epic game with a game folder.
pub fn mods_folder(paths: &JsonObject) -> Option<String> {
    let game = text(paths, "gamePath");
    (is_epic(paths) && !game.is_empty()).then(|| node_join(&[&game, "mods"]))
}

/// The `(id, path)` of every folder scanned like a custom mod folder: the implicit Epic one, then the configured ones.
pub fn mod_folders(paths: &JsonObject) -> Vec<(String, String)> {
    let field = |folder: &Json, key: &str| folder.get(key).and_then(Json::as_str).unwrap_or_default().to_owned();
    mods_folder(paths)
        .map(|folder| (MODS_SOURCE_ID.to_owned(), folder))
        .into_iter()
        .chain(custom_folders(paths).iter().map(|folder| (field(folder, "id"), field(folder, "path"))))
        .collect()
}

/// The custom source ids the source order knows.
pub fn mod_source_ids(paths: &JsonObject) -> Vec<String> {
    is_epic(paths)
        .then(|| MODS_SOURCE_ID.to_owned())
        .into_iter()
        .chain(custom_folders(paths).iter().filter_map(|folder| folder.get("id").and_then(Json::as_str).map(str::to_owned)))
        .collect()
}

// ---- Parsing -------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallEntry {
    pub location: String,
    pub app_name: String,
}

/// A `Manifests\*.item` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemManifest {
    pub app_name: String,
    pub location: String,
    pub launch_executable: String,
    pub display_name: String,
}

fn field(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn parse_json(text: &str) -> Option<Value> {
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// `LauncherInstalled.dat`. Malformed data lists nothing.
pub fn parse_launcher_installed(text: &str) -> Vec<InstallEntry> {
    let Some(value) = parse_json(text) else { return Vec::new() };
    value
        .get("InstallationList")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|entry| InstallEntry { location: field(entry, "InstallLocation"), app_name: field(entry, "AppName") })
        .filter(|entry| !entry.location.is_empty())
        .collect()
}

pub fn parse_item(text: &str) -> Option<ItemManifest> {
    let value = parse_json(text)?;
    let item = ItemManifest {
        app_name: field(&value, "AppName"),
        location: field(&value, "InstallLocation"),
        launch_executable: field(&value, "LaunchExecutable"),
        display_name: field(&value, "DisplayName"),
    };
    (!item.location.is_empty()).then_some(item)
}

/// The `AppName` of an `.egstore\<GUID>.mancpn`.
pub fn parse_mancpn(text: &str) -> Option<String> {
    Some(field(&parse_json(text)?, "AppName")).filter(|name| !name.is_empty())
}

/// What may go into the launch URL.
pub fn is_valid_app_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppCandidate {
    pub app_name: String,
    /// The size of the matching `.egstore\<GUID>.manifest`.
    pub manifest_size: Option<u64>,
    pub has_launch_executable: bool,
}

/// The base game among the apps of one install (DLC share the folder): the largest `.manifest`, else one with a launch
/// executable, else the first.
pub fn choose_app_name(candidates: &[AppCandidate]) -> Option<String> {
    let valid: Vec<&AppCandidate> = candidates.iter().filter(|candidate| is_valid_app_name(&candidate.app_name)).collect();
    let largest = valid
        .iter()
        .filter_map(|candidate| candidate.manifest_size.map(|size| (size, *candidate)))
        .max_by_key(|(size, _)| *size)
        .map(|(_, candidate)| candidate);
    largest
        .or_else(|| valid.iter().copied().find(|candidate| candidate.has_launch_executable))
        .or_else(|| valid.first().copied())
        .map(|candidate| candidate.app_name.clone())
}

/// A path for comparisons: one separator, no trailing one, lower case (the Windows file system ignores case).
pub fn path_key(path: &str) -> String {
    let unified = path.replace('/', "\\");
    let unified = unified.strip_prefix(r"\\?\").unwrap_or(&unified);
    let parts: Vec<&str> = unified.split('\\').filter(|part| !part.is_empty() && *part != ".").collect();
    parts.join("\\").to_lowercase()
}

/// `path` is inside `folder` (not the folder itself). A path with `..` is never inside.
pub fn is_within(path: &str, folder: &str) -> bool {
    let (path, folder) = (path_key(path), path_key(folder));
    !folder.is_empty()
        && !path.split('\\').any(|part| part == "..")
        && path.strip_prefix(&folder).is_some_and(|rest| rest.starts_with('\\'))
}

// ---- Reading the disk ----------------------------------------------------------------------------------------------

/// `%ProgramData%`, on Windows only.
pub fn program_data_folder() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    std::env::var_os("ProgramData").map(PathBuf::from)
}

fn read_launcher_installed(program_data: &Path) -> Vec<InstallEntry> {
    let file = program_data.join("Epic").join("UnrealEngineLauncher").join("LauncherInstalled.dat");
    std::fs::read_to_string(file).map(|text| parse_launcher_installed(&text)).unwrap_or_default()
}

fn files_with_extension(folder: &Path, extension: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|found| found.eq_ignore_ascii_case(extension)))
        .collect();
    files.sort();
    files
}

fn read_items(program_data: &Path) -> Vec<ItemManifest> {
    let folder = program_data.join("Epic").join("EpicGamesLauncher").join("Data").join("Manifests");
    files_with_extension(&folder, "item")
        .iter()
        .filter_map(|file| parse_item(&std::fs::read_to_string(file).ok()?))
        .collect()
}

/// Whether the install at `location` can be taken for `game`: the game's executable and `data\manifest.txt` are there.
/// Pharaoh and Pharaoh Dynasties share the executable, so only an install that names Dynasties is assigned (to
/// Dynasties); the other stays for the user to pick.
pub fn accepts_install(game: &GameInfo, location: &Path, display_names: &[String]) -> bool {
    if !location.join(game.process).is_file() || !location.join("data").join("manifest.txt").is_file() {
        return false;
    }
    let shares_executable = games::GAMES.iter().any(|other| other.id != game.id && other.process == game.process);
    if !shares_executable {
        return true;
    }
    let folder = location.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let names_dynasties = std::iter::once(&folder).chain(display_names).any(|name| name.to_lowercase().contains("dynasties"));
    game.id == "dynasties" && names_dynasties
}

/// The install folder of `game`: from `LauncherInstalled.dat`, else from the `.item` manifests.
pub fn find_game_install(program_data: &Path, game: &str) -> Option<PathBuf> {
    let info = games::game(game)?;
    let items = read_items(program_data);
    let names_of = |location: &str| -> Vec<String> {
        items.iter().filter(|item| path_key(&item.location) == path_key(location)).map(|item| item.display_name.clone()).collect()
    };
    let listed = read_launcher_installed(program_data);
    listed
        .iter()
        .map(|entry| &entry.location)
        .chain(items.iter().map(|item| &item.location))
        .map(|location| (location, PathBuf::from(node_join(&[location]))))
        .find(|(location, folder)| accepts_install(info, folder, &names_of(location)))
        .map(|(_, folder)| folder)
}

/// The `AppName` of the base game installed in `install`, for the launch URL.
pub fn find_app_name(program_data: Option<&Path>, install: &Path) -> Option<String> {
    let items = program_data.map(read_items).unwrap_or_default();
    let here = path_key(&install.to_string_lossy());
    let has_launch_executable = |app_name: &str| items.iter().any(|item| item.app_name == app_name && !item.launch_executable.is_empty());
    let mut candidates: Vec<AppCandidate> = files_with_extension(&install.join(".egstore"), "mancpn")
        .iter()
        .filter_map(|file| {
            let app_name = parse_mancpn(&std::fs::read_to_string(file).ok()?)?;
            let manifest_size = std::fs::metadata(file.with_extension("manifest")).ok().map(|metadata| metadata.len());
            Some(AppCandidate { has_launch_executable: has_launch_executable(&app_name), app_name, manifest_size })
        })
        .collect();
    if candidates.is_empty() {
        let listed = program_data.map(read_launcher_installed).unwrap_or_default();
        candidates = listed
            .iter()
            .filter(|entry| path_key(&entry.location) == here)
            .map(|entry| &entry.app_name)
            .chain(items.iter().filter(|item| path_key(&item.location) == here).map(|item| &item.app_name))
            .map(|app_name| AppCandidate { app_name: app_name.clone(), manifest_size: None, has_launch_executable: has_launch_executable(app_name) })
            .collect();
    }
    choose_app_name(&candidates)
}

/// Whether a folder the user picked is an Epic install: it has `.egstore` and is not in a Steam library.
pub fn is_epic_folder(folder: &Path) -> bool {
    let in_steam_library = format!("\\{}\\", path_key(&folder.to_string_lossy())).contains("\\steamapps\\common\\");
    !in_steam_library && folder.join(".egstore").is_dir()
}

#[cfg(test)]
#[path = "epic_tests.rs"]
mod tests;
