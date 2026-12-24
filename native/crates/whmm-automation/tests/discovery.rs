//! Ports of `vanilla.node.test.ts` (discovery) and `packNames.node.test.ts`.
mod common;

use std::collections::HashMap;

use common::{context, Workspace};
use whmm_automation::discovery::{
    discover_game_folders_with, parse_manifest_pack_names, validate_manifest_pack_name, Host,
    Platform, WindowsMetadata,
};
use whmm_automation::pack_names::{is_bare_pack_name, resolve_pack_inputs};
use whmm_automation::{Code, Context, Json, JsonObject};

struct Fake {
    home: String,
    wsl: HashMap<&'static str, String>,
    windows: WindowsMetadata,
}

impl Host for Fake {
    fn platform(&self) -> Platform {
        Platform::Linux
    }
    fn home(&self) -> String {
        self.home.clone()
    }
    fn wsl_path(&self, value: &str) -> Option<String> {
        self.wsl.get(value).cloned()
    }
    fn windows_metadata(&self) -> WindowsMetadata {
        self.windows.clone()
    }
}

fn fake(home: &Workspace) -> Fake {
    Fake {
        home: home.path(""),
        wsl: HashMap::new(),
        windows: WindowsMetadata::default(),
    }
}

fn with_env(mut context: Context, pairs: &[(&str, &str)]) -> Context {
    context.environment = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    context
}

fn config(space: &Workspace, relative: &str, data: &str, content: Option<&str>) {
    let quoted = |text: &str| Json::Str(text.to_string()).to_json_string();
    let content = content.map_or(String::new(), |c| {
        format!(",\"contentFolder\":{}", quoted(c))
    });
    let json = format!(
        "{{\"gameFolderPaths\":{{\"wh3\":{{\"dataFolder\":{}{content}}}}}}}",
        quoted(data)
    );
    space.write(relative, json.as_bytes());
}

fn game_data(space: &Workspace, relative: &str) -> String {
    space.write(&format!("{relative}/manifest.txt"), b"base.pack\n");
    space.path(relative)
}

#[test]
fn reads_the_saved_data_folder_and_needs_a_manifest() {
    let space = Workspace::new();
    let data = game_data(&space, "game");
    config(&space, "wh3mm/config.json", &data, None);
    let root = space.path("");
    let env = with_env(context(Some(&[&root]), None), &[("XDG_CONFIG_HOME", &root)]);
    assert_eq!(
        discover_game_folders_with(&env, &fake(&space))
            .unwrap()
            .data_path,
        data
    );
    space.write("wh3mm/config.json", b"{}");
    let error = discover_game_folders_with(&env, &fake(&space)).unwrap_err();
    assert_eq!(error.code, Code::InvalidArgument);
    assert!(error.message.contains("--game-data"));
}

#[test]
fn skips_stale_settings_and_finds_a_steam_library() {
    let space = Workspace::new();
    let quoted = |text: &str| Json::Str(text.to_string()).to_json_string();
    config(
        &space,
        "config/wh3mm/config.json",
        &space.path("removed-game"),
        None,
    );
    let library = space.mkdir("other Steam library");
    space.write(
        ".local/share/Steam/steamapps/libraryfolders.vdf",
        format!(
            "\"libraryfolders\"\n{{\n\"0\"\n{{\n\"path\" {}\n}}\n}}\n",
            quoted(&library).replace("\\\\", "\\")
        )
        .as_bytes(),
    );
    let manifest = |install: &str| {
        format!("\"AppState\"\n{{\n\"appid\" \"1142710\"\n\"installdir\" \"{install}\"\n}}\n")
    };
    let acf = "other Steam library/steamapps/appmanifest_1142710.acf";
    space.write(acf, manifest("Custom WH3 directory").as_bytes());
    let data = game_data(
        &space,
        "other Steam library/steamapps/common/Custom WH3 directory/data",
    );
    let env = with_env(
        context(None, None),
        &[("XDG_CONFIG_HOME", &space.path("config"))],
    );
    assert_eq!(
        discover_game_folders_with(&env, &fake(&space))
            .unwrap()
            .data_path,
        data
    );
    space.write(acf, manifest("../outside").as_bytes());
    assert!(discover_game_folders_with(&env, &fake(&space)).is_err());
}

// WSL paths are POSIX paths, so this needs a POSIX file system.
#[cfg(unix)]
#[test]
fn under_wsl_reads_the_windows_settings_and_converts_paths() {
    let space = Workspace::new();
    let app_data = space.mkdir("windows-profile");
    let data = game_data(&space, "custom-mount/game/data");
    config(
        &space,
        "windows-profile/wh3mm/config.json",
        "Z:\\Games\\WH3\\data",
        None,
    );
    let mut host = fake(&space);
    host.windows.app_data = Some("D:\\Profile".to_string());
    host.wsl.insert("D:\\Profile", app_data);
    host.wsl.insert("Z:\\Games\\WH3\\data", data.clone());
    let root = space.path("");
    let env = with_env(
        context(Some(&[&root]), None),
        &[("WSL_DISTRO_NAME", "test")],
    );
    assert_eq!(
        discover_game_folders_with(&env, &host).unwrap().data_path,
        data
    );
    // Allowing the game alone does not grant access to the Windows config.
    let env = with_env(
        context(Some(&[&data]), None),
        &[("WSL_DISTRO_NAME", "test")],
    );
    assert!(discover_game_folders_with(&env, &host)
        .unwrap_err()
        .message
        .contains("MCP read roots"));
}

#[test]
fn the_environment_override_is_authoritative_and_discovery_cancels() {
    let space = Workspace::new();
    let missing = space.path("not-installed");
    let env = with_env(context(None, None), &[("WHMM_GAME_DATA_PATH", &missing)]);
    assert_eq!(
        discover_game_folders_with(&env, &fake(&space))
            .unwrap()
            .data_path,
        missing
    );
    env.cancel.cancel();
    assert_eq!(
        discover_game_folders_with(&env, &fake(&space))
            .unwrap_err()
            .code,
        Code::Cancelled
    );
}

#[test]
fn manifest_names() {
    assert_eq!(
        parse_manifest_pack_names("a.pack\t123\r\n  B.PACK 1\nreadme.txt\n\n"),
        ["a.pack", "B.PACK"]
    );
    assert_eq!(
        validate_manifest_pack_name("data.pack").unwrap(),
        "data.pack"
    );
    for bad in ["", "/a.pack", "C:a.pack", "../a.pack", "a//b.pack"] {
        assert_eq!(
            validate_manifest_pack_name(bad).unwrap_err().code,
            Code::Validation,
            "{bad}"
        );
    }
}

#[test]
fn bare_pack_names_resolve_in_data_then_workshop() {
    assert!(is_bare_pack_name("pj_console.pack") && is_bare_pack_name("PJ.PACK"));
    for value in [
        "dir/x.pack",
        "dir\\x.pack",
        "/abs/x.pack",
        "C:x.pack",
        "x.lua",
        ".pack",
    ] {
        assert!(!is_bare_pack_name(value), "{value}");
    }
    let space = Workspace::new();
    let data = game_data(&space, "steamapps/common/Game/data");
    let workshop = "steamapps/workshop/content/1142710";
    let in_data = space.pack("steamapps/common/Game/data/both_zz.pack", &["a"]);
    space.pack(&format!("{workshop}/111/both_zz.pack"), &["a"]);
    let only = space.pack(&format!("{workshop}/222/ws_only_zz.pack"), &["a"]);
    space.pack(&format!("{workshop}/111/dup_zz.pack"), &["a"]);
    space.pack(&format!("{workshop}/222/dup_zz.pack"), &["a"]);
    let env = context(None, None);
    let resolve = |name: &str| {
        let mut request = JsonObject::new();
        request.insert("packPath", Json::from(name));
        request.insert("gameDataPath", Json::from(data.as_str()));
        resolve_pack_inputs(&env, &mut request)
            .map(|found| (request.get("packPath").cloned(), found.len()))
    };
    assert_eq!(
        resolve("both_zz.pack").unwrap(),
        (Some(Json::from(in_data)), 1)
    );
    assert_eq!(
        resolve("ws_only_zz.pack").unwrap(),
        (Some(Json::from(only)), 1)
    );
    assert_eq!(resolve("dup_zz.pack").unwrap_err().code, Code::Conflict);
    assert_eq!(
        resolve("nope_zz.pack").unwrap_err().code,
        Code::InvalidArgument
    );
}
