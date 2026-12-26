//! Game folder discovery and the mod source order (`steamPaths.ts`, `getFolderPaths` and `normalizeModSourceOrder`).
use std::path::{Path, PathBuf};

use super::games;
use crate::game_paths::{read_steam_library_folders, registry_install_path, steam_app_manifest_exists};

pub const DATA_SOURCE_ID: &str = "data";
pub const WORKSHOP_SOURCE_ID: &str = "workshop";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamAppLocation {
    pub steam_install_path: String,
    pub steam_apps_folder: String,
}

fn unique(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen: Vec<PathBuf> = Vec::new();
    for path in paths {
        if !seen.contains(&path) {
            seen.push(path);
        }
    }
    seen
}

/// `getSteamInstallCandidates`: the conventional Steam roots of native, Flatpak and Snap installs.
pub fn steam_install_candidates(platform: &str, home: &Path) -> Vec<PathBuf> {
    match platform {
        "linux" => unique(vec![
            home.join(".steam").join("steam"),
            home.join(".steam").join("root"),
            home.join(".steam").join("debian-installation"),
            home.join(".local").join("share").join("Steam"),
            home.join(".var").join("app").join("com.valvesoftware.Steam").join(".local").join("share").join("Steam"),
            home.join(".var").join("app").join("com.valvesoftware.Steam").join(".steam").join("steam"),
            home.join("snap").join("steam").join("common").join(".local").join("share").join("Steam"),
            home.join("snap").join("steam").join("common").join(".steam").join("steam"),
        ]),
        "darwin" => vec![home.join("Library").join("Application Support").join("Steam")],
        _ => Vec::new(),
    }
}

/// Steam's folder as the registry records it: the user's `SteamPath`, else the machine's `InstallPath`.
#[cfg(windows)]
pub fn steam_path_from_registry() -> Option<String> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;
    [
        (HKEY_CURRENT_USER, "Software\\Valve\\Steam", "SteamPath"),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\Valve\\Steam", "InstallPath"),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\Valve\\Steam", "InstallPath"),
    ]
    .into_iter()
    .find_map(|(hive, key, value)| {
        let found: String = RegKey::predef(hive).open_subkey(key).ok()?.get_value(value).ok()?;
        (!found.is_empty()).then_some(found)
    })
}

/// `findSteamInstallPath`: the first candidate that is a folder.
pub fn find_steam_install_path(platform: &str, home: &Path) -> Option<PathBuf> {
    steam_install_candidates(platform, home).into_iter().find(|candidate| candidate.is_dir())
}

/// `findSteamAppLocation`: the Steam library that holds the app's manifest. `steam_install_path` limits the search to one
/// install; without it every conventional install of the platform is searched.
pub fn find_steam_app_location(
    app_id: &str,
    steam_install_path: Option<&str>,
    platform: &str,
    home: &Path,
) -> Option<SteamAppLocation> {
    for install in steam_installs(steam_install_path, platform, home) {
        for root in library_roots(&install) {
            if has_app_manifest(&root, app_id) {
                return Some(SteamAppLocation {
                    steam_install_path: install.to_string_lossy().into_owned(),
                    steam_apps_folder: root.join("steamapps").to_string_lossy().into_owned(),
                });
            }
        }
    }
    None
}

fn steam_installs(steam_install_path: Option<&str>, platform: &str, home: &Path) -> Vec<PathBuf> {
    match steam_install_path {
        Some(path) if !path.is_empty() => vec![PathBuf::from(path)],
        _ => steam_install_candidates(platform, home),
    }
}

/// The libraries of one Steam install, itself included.
fn library_roots(install: &Path) -> Vec<PathBuf> {
    let library_file = install.join("steamapps").join("libraryfolders.vdf");
    let mut roots = vec![install.to_path_buf()];
    roots.extend(read_steam_library_folders(&library_file).into_iter().map(PathBuf::from));
    unique(roots)
}

fn has_app_manifest(library: &Path, app_id: &str) -> bool {
    steam_app_manifest_exists(&library.join("steamapps").join(format!("appmanifest_{app_id}.acf")))
}

pub fn home_dir() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default()
}

pub fn platform_name() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

/// The Windows registry's Steam `InstallPath` (None elsewhere).
pub fn registry_steam_install_path() -> Option<String> {
    registry_install_path().map(|units| String::from_utf16_lossy(&units))
}

/// `getSteamAppsFolder` without the bookkeeping: the `steamapps` folder holding `game`'s manifest.
pub fn discover_steam_apps_folder(game: &str) -> Option<String> {
    let info = games::game(game)?;
    let platform = platform_name();
    // Windows obtains its install root from the registry. Unix discovery inspects every conventional installation,
    // because native, Flatpak and Snap Steam can coexist.
    let install = if cfg!(windows) { Some(registry_steam_install_path()?) } else { None };
    let location = find_steam_app_location(info.steam_id, install.as_deref(), platform, &home_dir())?;
    Some(location.steam_apps_folder)
}

/// The games a Steam library has, each with that library's `steamapps` folder. Reads the library list only once.
pub fn discover_installed_steam_games() -> Vec<(&'static str, String)> {
    let install = if cfg!(windows) { registry_steam_install_path() } else { None };
    if cfg!(windows) && install.is_none() {
        return Vec::new();
    }
    let roots: Vec<PathBuf> = steam_installs(install.as_deref(), platform_name(), &home_dir()).iter().flat_map(|install| library_roots(install)).collect();
    installed_games_in(&roots)
}

/// A manifest alone can outlive the install, so the game's folder has to be there too.
fn installed_games_in(libraries: &[PathBuf]) -> Vec<(&'static str, String)> {
    games::GAMES
        .iter()
        .filter_map(|game| {
            let library = libraries
                .iter()
                .find(|library| has_app_manifest(library, game.steam_id) && library.join("steamapps").join("common").join(game.folder).is_dir())?;
            Some((game.id, library.join("steamapps").to_string_lossy().into_owned()))
        })
        .collect()
}

/// Lexical `path.join`/`path.resolve` normalisation: joins the parts with the platform separator, resolves `.` and
/// `..` and drops repeated separators. A trailing separator of the last part is kept (Node's `path.join` does).
pub fn node_join(parts: &[&str]) -> String {
    let separator = std::path::MAIN_SEPARATOR;
    let separator_text = separator.to_string();
    let trailing = parts.last().is_some_and(|last| last.ends_with(['/', '\\']));
    let joined =
        parts.iter().filter(|part| !part.is_empty()).map(|part| part.replace(['/', '\\'], &separator_text)).collect::<Vec<_>>().join(&separator_text);
    // The root: a drive (`C:`, with or without a following separator) or a leading separator.
    let bytes = joined.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let mut prefix = String::new();
    let mut rest = joined.as_str();
    if has_drive {
        prefix.push_str(&joined[..2]);
        rest = &joined[2..];
    }
    let absolute = rest.starts_with(separator);
    if absolute {
        prefix.push(separator);
    }
    let mut stack: Vec<&str> = Vec::new();
    for segment in rest.split(separator) {
        match segment {
            "" | "." => {}
            ".." => {
                if stack.last().is_some_and(|last| *last != "..") {
                    stack.pop();
                } else if !absolute {
                    stack.push("..");
                }
            }
            other => stack.push(other),
        }
    }
    let mut out = format!("{prefix}{}", stack.join(&separator_text));
    if out.is_empty() {
        out.push('.');
    }
    if trailing && !out.ends_with(separator) {
        out.push(separator);
    }
    out
}

/// `path.resolve(path)`: absolute, lexically normalised, without a trailing separator (except for a root).
pub fn node_resolve(path: &str) -> String {
    let absolute = std::path::absolute(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_owned());
    let joined = node_join(&[&absolute]);
    let separator = std::path::MAIN_SEPARATOR;
    let is_root = joined.len() <= 3 && (joined.ends_with(separator) && (joined.len() == 1 || joined.as_bytes().get(1) == Some(&b':')));
    if !is_root && joined.len() > 1 && joined.ends_with(separator) {
        joined[..joined.len() - 1].to_owned()
    } else {
        joined
    }
}

/// `normalizeModSourceOrder` (`modSources.ts`).
pub fn normalize_mod_source_order(custom_ids: &[String], order: &[String], can_reorder_built_in: bool) -> Vec<String> {
    let mut valid: Vec<&str> = vec![DATA_SOURCE_ID, WORKSHOP_SOURCE_ID];
    valid.extend(custom_ids.iter().map(String::as_str));
    let mut result: Vec<String> = Vec::new();
    for id in order {
        if valid.contains(&id.as_str()) && !result.contains(id) {
            result.push(id.clone());
        }
    }
    if !result.iter().any(|id| id == DATA_SOURCE_ID) {
        result.insert(0, DATA_SOURCE_ID.to_owned());
    }
    if !result.iter().any(|id| id == WORKSHOP_SOURCE_ID) {
        result.push(WORKSHOP_SOURCE_ID.to_owned());
    }
    let mut next_insert = result.iter().position(|id| id == DATA_SOURCE_ID).unwrap_or(0) + 1;
    for id in custom_ids {
        if !result.contains(id) {
            result.insert(next_insert, id.clone());
            next_insert += 1;
        }
    }
    if !can_reorder_built_in {
        let data = result.iter().position(|id| id == DATA_SOURCE_ID);
        let workshop = result.iter().position(|id| id == WORKSHOP_SOURCE_ID);
        if let (Some(data), Some(workshop)) = (data, workshop) {
            if workshop < data {
                result.swap(workshop, data);
            }
        }
    }
    result
}

/// `insertCustomSourceAfterData` (`modSources.ts`).
pub fn insert_custom_source_after_data(order: &[String], source_id: &str) -> Vec<String> {
    let mut remaining: Vec<String> = order.iter().filter(|id| id.as_str() != source_id).cloned().collect();
    let index = remaining.iter().position(|id| id == DATA_SOURCE_ID).map(|index| index + 1).unwrap_or(0);
    remaining.insert(index, source_id.to_owned());
    remaining
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn source_order_matches_the_typescript_rules() {
        assert_eq!(normalize_mod_source_order(&[], &[], false), s(&["data", "workshop"]));
        assert_eq!(normalize_mod_source_order(&s(&["c1"]), &s(&["workshop", "c1"]), true), s(&["data", "workshop", "c1"]));
        assert_eq!(normalize_mod_source_order(&s(&["c1"]), &s(&["workshop", "data", "c1"]), true), s(&["workshop", "data", "c1"]));
        assert_eq!(normalize_mod_source_order(&s(&["c1"]), &s(&["workshop", "data", "c1"]), false), s(&["data", "workshop", "c1"]));
        assert_eq!(normalize_mod_source_order(&s(&["c1", "c2"]), &s(&["data", "gone", "data", "workshop"]), true), s(&["data", "c1", "c2", "workshop"]));
        assert_eq!(insert_custom_source_after_data(&s(&["data", "workshop"]), "c9"), s(&["data", "c9", "workshop"]));
        assert_eq!(insert_custom_source_after_data(&s(&["data", "c9", "workshop"]), "c9"), s(&["data", "c9", "workshop"]));
    }

    #[cfg(windows)]
    #[test]
    fn node_join_normalises_like_path_join() {
        assert_eq!(node_join(&[r"C:\Games\WH3", "/data/"]), r"C:\Games\WH3\data\");
        assert_eq!(node_join(&[r"K:\SteamLibrary\steamapps\common\Total War WARHAMMER III", "..", "..", "workshop", "content", "1142710"]), r"K:\SteamLibrary\steamapps\workshop\content\1142710");
        assert_eq!(node_join(&[r"C:\a", "data"]), r"C:\a\data");
    }

    #[test]
    fn finds_the_library_holding_the_manifest() {
        let root = std::env::temp_dir().join(format!("whmm-steam-{}", std::process::id()));
        let install = root.join("steam");
        let library = root.join("lib");
        std::fs::create_dir_all(install.join("steamapps")).unwrap();
        std::fs::create_dir_all(library.join("steamapps")).unwrap();
        std::fs::write(library.join("steamapps").join("appmanifest_1142710.acf"), "x").unwrap();
        let vdf = format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n", library.to_string_lossy().replace('\\', "\\\\"));
        std::fs::write(install.join("steamapps").join("libraryfolders.vdf"), vdf).unwrap();
        let found = find_steam_app_location("1142710", Some(install.to_str().unwrap()), "win32", &root).unwrap();
        assert_eq!(found.steam_apps_folder, library.join("steamapps").to_string_lossy());
        assert_eq!(found.steam_install_path, install.to_string_lossy());
        assert!(find_steam_app_location("999", Some(install.to_str().unwrap()), "win32", &root).is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_manifest_without_its_game_folder_is_not_an_installed_game() {
        let library = std::env::temp_dir().join(format!("whmm-installed-{}", std::process::id()));
        std::fs::create_dir_all(library.join("steamapps/common/Total War WARHAMMER III")).unwrap();
        for id in ["1142710", "594570"] {
            std::fs::write(library.join(format!("steamapps/appmanifest_{id}.acf")), b"").unwrap();
        }
        let found = installed_games_in(std::slice::from_ref(&library));
        assert_eq!(found, [("wh3", library.join("steamapps").to_string_lossy().into_owned())]);
        std::fs::remove_dir_all(library).unwrap();
    }

    #[test]
    fn linux_candidates_are_the_conventional_roots() {
        let home = Path::new("/home/u");
        let candidates = steam_install_candidates("linux", home);
        assert_eq!(candidates.len(), 8);
        assert!(candidates[0].ends_with(".steam/steam") || candidates[0].ends_with(r".steam\steam"));
        assert!(steam_install_candidates("win32", home).is_empty());
        assert_eq!(steam_install_candidates("darwin", home).len(), 1);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const WH3: &str = "1142710";

    fn home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("whmm-steam-roots-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A Steam install at `root`, with the game in `library` (which `libraryfolders.vdf` names unless it is the root).
    fn steam(root: &Path, library: &Path) {
        std::fs::create_dir_all(root.join("steamapps")).unwrap();
        std::fs::create_dir_all(library.join("steamapps")).unwrap();
        std::fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
                root.display(),
                library.display()
            ),
        )
        .unwrap();
        std::fs::write(library.join(format!("steamapps/appmanifest_{WH3}.acf")), "\"AppState\" {}").unwrap();
    }

    fn found(home: &Path) -> SteamAppLocation {
        find_steam_app_location(WH3, None, "linux", home).expect("the game is found")
    }

    #[test]
    fn native_flatpak_and_snap_installs_with_the_game_in_a_second_library() {
        for (tag, install) in [
            ("native", ".local/share/Steam"),
            ("flatpak", ".var/app/com.valvesoftware.Steam/.local/share/Steam"),
            ("snap", "snap/steam/common/.local/share/Steam"),
        ] {
            let home = home(tag);
            // Accents, a space and a quote-like character in the library's name.
            let library = home.join("Spiele Bibliothek é'");
            steam(&home.join(install), &library);
            let location = found(&home);
            assert_eq!(Path::new(&location.steam_install_path), home.join(install), "{tag}");
            assert_eq!(Path::new(&location.steam_apps_folder), library.join("steamapps"), "{tag}");
            std::fs::remove_dir_all(home).unwrap();
        }
    }

    #[test]
    fn the_usual_link_to_the_install_and_libraries_that_differ_only_in_case() {
        let home = home("link");
        let install = home.join(".local/share/Steam");
        let library = home.join("Games");
        // Only one of the two folders holds the game.
        std::fs::create_dir_all(home.join("games/steamapps")).unwrap();
        steam(&install, &library);
        std::fs::create_dir_all(home.join(".steam")).unwrap();
        symlink(&install, home.join(".steam/steam")).unwrap();
        let location = found(&home);
        assert_eq!(Path::new(&location.steam_install_path), home.join(".steam/steam"));
        assert_eq!(Path::new(&location.steam_apps_folder), library.join("steamapps"));
        std::fs::remove_dir_all(home).unwrap();
    }

    /// `steamPaths`: a stale root is passed over, numbered libraries are searched in number order, and an install
    /// without a library file still finds its own game.
    #[test]
    fn a_stale_root_is_passed_over_and_libraries_are_searched_in_number_order() {
        let home = home("order");
        let flatpak = home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam");
        std::fs::create_dir_all(home.join(".steam/steam/steamapps")).unwrap();
        std::fs::create_dir_all(flatpak.join("steamapps")).unwrap();
        assert!(find_steam_app_location(WH3, None, "linux", &home).is_none());
        std::fs::write(flatpak.join(format!("steamapps/appmanifest_{WH3}.acf")), "m").unwrap();
        assert_eq!(Path::new(&found(&home).steam_install_path), flatpak);

        let install = home.join("Steam");
        let (two, ten) = (home.join("LibraryTwo"), home.join("LibraryTen"));
        for library in [&two, &ten] {
            std::fs::create_dir_all(library.join("steamapps")).unwrap();
            std::fs::write(library.join(format!("steamapps/appmanifest_{WH3}.acf")), "m").unwrap();
        }
        std::fs::create_dir_all(install.join("steamapps")).unwrap();
        let text = format!(
            "\"libraryfolders\"\n{{\n\"10\" \"{}\"\n\"2\"\n{{\n\"path\" \"{}\"\n}}\n}}\n",
            ten.display(),
            two.display()
        );
        std::fs::write(install.join("steamapps/libraryfolders.vdf"), text).unwrap();
        let search = || find_steam_app_location(WH3, Some(&install.to_string_lossy()), "linux", &home);
        assert_eq!(Path::new(&search().unwrap().steam_apps_folder), two.join("steamapps"));

        std::fs::remove_file(install.join("steamapps/libraryfolders.vdf")).unwrap();
        assert!(search().is_none());
        std::fs::write(install.join(format!("steamapps/appmanifest_{WH3}.acf")), "m").unwrap();
        assert_eq!(Path::new(&search().unwrap().steam_apps_folder), install.join("steamapps"));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn saves_are_in_the_compatdata_of_the_games_library() {
        let home = home("saves");
        let library = home.join("Games");
        steam(&home.join(".local/share/Steam"), &library);
        let apps = found(&home).steam_apps_folder;
        let folder = super::super::saves::saves_folder_in_for_test("wh3", Path::new("unused"), Some(&home), Some(&apps));
        assert_eq!(
            folder,
            library.join(
                "steamapps/compatdata/1142710/pfx/drive_c/users/steamuser/AppData/Roaming/The Creative Assembly/Warhammer3/save_games"
            )
        );
        std::fs::remove_dir_all(home).unwrap();
    }
}
