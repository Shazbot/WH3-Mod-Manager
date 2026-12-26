use std::path::{Path, PathBuf};

use serde_json::json;
use whmm_core::json::Json;

use super::*;
use crate::app::mods::{build_all, ScanSource};
use crate::app::state::test_support::temp_dir;

fn paths(value: serde_json::Value) -> JsonObject {
    Json::parse(&value.to_string()).unwrap().as_obj().cloned().unwrap()
}

fn write(path: &Path, contents: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn install(root: &Path, name: &str, exe: &str) -> PathBuf {
    let folder = root.join(name);
    write(&folder.join(exe), b"");
    write(&folder.join("data").join("manifest.txt"), b"data.pack 1\n");
    folder
}

fn launcher_installed(program_data: &Path, locations: &[(&str, &str)]) {
    let list: Vec<_> = locations.iter().map(|(location, app)| json!({ "InstallLocation": location, "AppName": app })).collect();
    write(
        &program_data.join("Epic/UnrealEngineLauncher/LauncherInstalled.dat"),
        json!({ "InstallationList": list }).to_string().as_bytes(),
    );
}

fn item(program_data: &Path, file: &str, location: &Path, app: &str, executable: &str, display: &str) {
    write(
        &program_data.join("Epic/EpicGamesLauncher/Data/Manifests").join(file),
        json!({ "AppName": app, "InstallLocation": location.to_string_lossy(), "LaunchExecutable": executable, "DisplayName": display })
            .to_string()
            .as_bytes(),
    );
}

#[test]
fn the_installed_list_is_parsed_and_malformed_data_lists_nothing() {
    let text = r#"{"InstallationList":[{"InstallLocation":"I:\\games/Troy","AppName":"base"},{"InstallLocation":"I:\\games/Troy","AppName":"dlc"},{"AppName":"nowhere"}]}"#;
    let entries = parse_launcher_installed(text);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0], InstallEntry { location: r"I:\games/Troy".into(), app_name: "base".into() });
    for bad in ["", "not json", "[]", r#"{"InstallationList":5}"#] {
        assert!(parse_launcher_installed(bad).is_empty(), "{bad}");
    }
    assert_eq!(parse_mancpn(r#"{"AppName":"x"}"#).as_deref(), Some("x"));
    assert_eq!(parse_mancpn("{"), None);
}

#[test]
fn an_install_needs_the_exe_and_the_manifest_and_is_found_with_mixed_separators() {
    let root = temp_dir("epic-find");
    let program_data = root.join("pd");
    let troy = install(&root, "games/Troy", "Troy.exe");
    let mixed = troy.to_string_lossy().replace('\\', "/");
    // The same folder twice (base game and DLC), after one that is no install.
    launcher_installed(&program_data, &[("Z:/nothing/here", "x"), (&mixed, "base"), (&mixed, "dlc")]);
    assert_eq!(path_key(&find_game_install(&program_data, "troy").unwrap().to_string_lossy()), path_key(&troy.to_string_lossy()));
    assert_eq!(find_game_install(&program_data, "wh3"), None);
    std::fs::remove_file(troy.join("data/manifest.txt")).unwrap();
    assert_eq!(find_game_install(&program_data, "troy"), None);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn item_manifests_are_the_fallback() {
    let root = temp_dir("epic-item");
    let program_data = root.join("pd");
    let troy = install(&root, "Troy", "Troy.exe");
    write(&program_data.join("Epic/UnrealEngineLauncher/LauncherInstalled.dat"), b"{ broken");
    item(&program_data, "a.item", &troy, "fromItem", "Launcher.exe", "Troy");
    assert_eq!(find_game_install(&program_data, "troy"), Some(PathBuf::from(node_join(&[&troy.to_string_lossy()]))));
    // Without `.egstore` the app name comes from the launcher's data.
    assert_eq!(find_app_name(Some(&program_data), &troy).as_deref(), Some("fromItem"));
    assert_eq!(find_app_name(None, &troy), None);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_base_game_is_the_app_with_the_largest_manifest() {
    let candidate = |name: &str, size: Option<u64>, launch| AppCandidate { app_name: name.into(), manifest_size: size, has_launch_executable: launch };
    assert_eq!(choose_app_name(&[candidate("dlc", Some(222), true), candidate("base", Some(5_000_000), false)]).as_deref(), Some("base"));
    assert_eq!(choose_app_name(&[candidate("dlc", None, false), candidate("base", None, true)]).as_deref(), Some("base"));
    assert_eq!(choose_app_name(&[candidate("first", None, false), candidate("second", None, false)]).as_deref(), Some("first"));
    assert_eq!(choose_app_name(&[candidate("bad name", Some(9), true)]), None);
    assert_eq!(choose_app_name(&[]), None);

    let root = temp_dir("epic-app");
    write(&root.join(".egstore/AAA.mancpn"), br#"{"AppName":"dlc"}"#);
    write(&root.join(".egstore/AAA.manifest"), &[0; 222]);
    write(&root.join(".egstore/BBB.mancpn"), br#"{"AppName":"base"}"#);
    write(&root.join(".egstore/BBB.manifest"), &[0; 4096]);
    assert_eq!(find_app_name(None, &root).as_deref(), Some("base"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn pharaoh_and_dynasties_are_never_guessed() {
    let root = temp_dir("epic-pharaoh");
    let plain = install(&root, "TotalWarPharaoh", "Pharaoh.exe");
    let dynasties = install(&root, "TotalWarPharaohDynasties", "Pharaoh.exe");
    let (pharaoh, dyn_game) = (games::game("pharaoh").unwrap(), games::game("dynasties").unwrap());
    for (game, folder, names, accepted) in [
        (pharaoh, &plain, vec![], false),
        (dyn_game, &plain, vec![], false),
        (dyn_game, &dynasties, vec![], true),
        (pharaoh, &dynasties, vec![], false),
        (dyn_game, &plain, vec!["Total War: PHARAOH DYNASTIES".to_owned()], true),
        (pharaoh, &plain, vec!["Total War: PHARAOH DYNASTIES".to_owned()], false),
    ] {
        assert_eq!(accepts_install(game, folder, &names), accepted, "{} {folder:?} {names:?}", game.id);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_picked_folder_is_epic_by_its_egstore_outside_steam_libraries() {
    let root = temp_dir("epic-detect");
    let epic = root.join("games/Troy");
    let steam = root.join("lib/SteamApps/Common/Troy");
    let plain = root.join("games/Other");
    for folder in [&epic, &steam] {
        std::fs::create_dir_all(folder.join(".egstore")).unwrap();
    }
    std::fs::create_dir_all(&plain).unwrap();
    assert!(is_epic_folder(&epic));
    assert!(!is_epic_folder(&steam));
    assert!(!is_epic_folder(&plain));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn only_paths_below_the_folder_are_inside_it() {
    assert!(is_within(r"I:/Games/TROY/launcher\Launcher.exe", r"i:\games\troy\"));
    assert!(!is_within(r"I:\games\TROY2\Launcher.exe", r"I:\games\TROY"));
    assert!(!is_within(r"I:\games\TROY", r"I:\games\TROY"));
    assert!(!is_within(r"I:\games\TROY\..\x\Launcher.exe", r"I:\games\TROY"));
    assert!(!is_within(r"I:\x.exe", ""));
}

#[test]
fn an_empty_content_folder_is_ready_for_epic_only() {
    let base = json!({ "gamePath": "g", "dataFolder": "d", "contentFolder": "" });
    assert!(!folders_are_configured(&paths(base.clone())), "no store is Steam");
    let mut steam = paths(base.clone());
    steam.insert("store", "steam".into());
    assert!(!folders_are_configured(&steam));
    steam.insert("contentFolder", "c".into());
    assert!(folders_are_configured(&steam));
    let mut epic = paths(base);
    epic.insert("store", "epic".into());
    assert!(folders_are_configured(&epic));
    epic.insert("dataFolder", "".into());
    assert!(!folders_are_configured(&epic));
}

#[test]
fn an_epic_game_lists_its_mods_folder_two_levels_deep() {
    let root = temp_dir("epic-scan");
    let game = install(&root, "Troy", "Troy.exe");
    let data = game.join("data");
    write(&data.join("in_data.pack"), b"a");
    let folders = paths(json!({ "store": "epic", "gamePath": game.to_string_lossy(), "dataFolder": data.to_string_lossy() }));
    let source = |folders: &JsonObject| ScanSource {
        game: "troy".into(),
        game_path: game.to_string_lossy().into_owned(),
        data_folder: data.to_string_lossy().into_owned(),
        content_folder: String::new(),
        custom_folders: mod_folders(folders),
        epic: true,
    };
    let names = |source: &ScanSource| -> Vec<(String, String, String)> {
        let text = |mod_: &JsonObject, key: &str| mod_.get(key).and_then(Json::as_str).unwrap().to_owned();
        let mut listed: Vec<_> = build_all(source, &Default::default(), None)
            .unwrap()
            .mods
            .iter()
            .map(|mod_| (text(mod_, "name"), text(mod_, "sourceId"), text(mod_, "modDirectory")))
            .collect();
        listed.sort();
        listed
    };
    // A missing mods folder is normal.
    assert_eq!(names(&source(&folders)).len(), 1);

    let mods = game.join("mods");
    for pack in ["top.pack", "a/one.pack", "a/b/two.pack", "a/b/c/three.pack"] {
        write(&mods.join(pack), b"x");
    }
    let listed = names(&source(&folders));
    // Packs of the data folder carry the Wine drive on Linux, for the launch.
    let data_directory = format!("{}{}", if cfg!(target_os = "linux") { "Z:" } else { "" }, data.to_string_lossy());
    let directory = |relative: &[&str]| node_join(&[&[game.to_string_lossy().as_ref()], relative].concat());
    assert_eq!(
        listed,
        [
            ("in_data.pack".to_owned(), "data".to_owned(), data_directory),
            ("one.pack".to_owned(), MODS_SOURCE_ID.to_owned(), directory(&["mods", "a"])),
            ("top.pack".to_owned(), MODS_SOURCE_ID.to_owned(), directory(&["mods"])),
            ("two.pack".to_owned(), MODS_SOURCE_ID.to_owned(), directory(&["mods", "a", "b"])),
        ]
    );
    std::fs::remove_dir_all(root).unwrap();
}
