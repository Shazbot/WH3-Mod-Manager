use super::*;
use crate::app::state::test_support::temp_dir;

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|arg| (*arg).to_owned()).collect()
}

#[test]
fn the_game_argument_takes_a_known_id_in_either_form() {
    assert_eq!(
        requested_game(&args(&["-nogpu", "--game", "wh2"])).as_deref(),
        Some("wh2")
    );
    assert_eq!(
        requested_game(&args(&["--game=threeKingdoms"])).as_deref(),
        Some("threeKingdoms")
    );
    for ignored in [
        &["--game"][..],
        &["--game", "nope"],
        &["--game", "-nogpu"],
        &["--game="],
        &["wh2"],
        &[],
    ] {
        assert_eq!(requested_game(&args(ignored)), None, "{ignored:?}");
    }
}

#[test]
fn every_game_has_an_icon_and_a_file_name_windows_allows() {
    for game in games::GAMES {
        let ico = ico_from_png(icon_png(game.id).expect(game.id)).unwrap();
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 1, 0], "{}", game.id);
        assert!(
            matches!(ico[6], 0 | 80),
            "{}: width byte {}",
            game.id,
            ico[6]
        );
        assert_eq!(&ico[22..26], b"\x89PNG", "{}", game.id);
        assert!(!shortcut_name(game.id).contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']));
    }
}

#[test]
fn a_bad_game_or_location_creates_nothing() {
    let dir = temp_dir("shortcut-bad");
    assert!(create(&dir, "..\\wh3", "desktop").is_err());
    assert!(create(&dir, "wh3", "C:\\somewhere").is_err());
    assert!(!dir.join("shortcut_icons").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_desktop_entry_quotes_the_program_path() {
    let entry = desktop_entry(
        r#"/home/a b/"q"/$d/back\slash/100%/`t`/wh3mm"#,
        r"/i\c.png",
        "wh2",
    )
    .unwrap();
    let line = |key: &str| {
        entry
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .unwrap()
            .to_owned()
    };
    assert_eq!(
        line("Exec="),
        r#""/home/a b/\\"q\\"/\\$d/back\\\\slash/100%%/\\`t\\`/wh3mm" --game wh2"#
    );
    assert_eq!(line("Icon="), r"/i\\c.png");
    assert_eq!(line("Name="), "WH3 Mod Manager - Warhammer 2");
    assert!(desktop_entry("/a\nExec=x", "/i.png", "wh2").is_err());
}

#[test]
fn the_xdg_folders_follow_the_users_settings() {
    let dir = temp_dir("shortcut-xdg");
    let home = dir.join("home");
    let var = |set: Vec<(&'static str, std::path::PathBuf)>| {
        let home = home.clone();
        move |name: &str| {
            if name == "HOME" {
                return Some(home.clone().into_os_string());
            }
            set.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.clone().into_os_string())
        }
    };
    assert_eq!(
        xdg_folder(Location::Menu, var(vec![])).unwrap(),
        home.join(".local/share").join("applications")
    );
    assert_eq!(
        xdg_folder(
            Location::Menu,
            var(vec![("XDG_DATA_HOME", dir.join("data"))])
        )
        .unwrap(),
        dir.join("data/applications")
    );
    assert_eq!(
        xdg_folder(Location::Desktop, var(vec![])).unwrap(),
        home.join("Desktop")
    );
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(
        dir.join("config/user-dirs.dirs"),
        "# x\nXDG_DESKTOP_DIR=\"$HOME/Skrivbord\"\n",
    )
    .unwrap();
    assert_eq!(
        xdg_folder(
            Location::Desktop,
            var(vec![("XDG_CONFIG_HOME", dir.join("config"))])
        )
        .unwrap(),
        home.join("Skrivbord")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_desktop_file_is_written_executable_and_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("shortcut-desktop");
    let folder = dir.join("applications");
    write(&folder, Path::new("/old/wh3mm"), &dir, "wh2").unwrap();
    let path = write(&folder, Path::new("/new place/wh3mm"), &dir, "wh2").unwrap();
    let entry = std::fs::read_to_string(&path).unwrap();
    assert!(
        entry.contains("Exec=\"/new place/wh3mm\" --game wh2\n"),
        "{entry}"
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert!(dir.join("shortcut_icons/wh2.png").is_file());
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn a_shortcut_file_reads_back() {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
    use windows::Win32::System::Com::{
        CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    let dir = temp_dir("shortcut-lnk");
    let program = dir.join("app folder");
    std::fs::create_dir_all(&program).unwrap();
    let target = program.join("wh3mm.exe");
    std::fs::write(&target, b"").unwrap();
    let folder = dir.join("links");
    write(&folder, &target, &dir, "wh2").unwrap();
    let path = write(&folder, &target, &dir, "wh2").unwrap();
    assert_eq!(path, folder.join("WH3 Mod Manager - Warhammer 2.lnk"));

    let _com = platform::Com::new();
    let text = |buffer: &[u16]| {
        String::from_utf16_lossy(
            &buffer[..buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len())],
        )
    };
    let mut buffer = [0u16; 1024];
    // SAFETY: COM calls with buffers and strings that outlive them.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        link.cast::<IPersistFile>()
            .unwrap()
            .Load(&HSTRING::from(path.as_path()), STGM_READ)
            .unwrap();
        link.GetArguments(&mut buffer).unwrap();
        assert_eq!(text(&buffer), "--game wh2");
        let mut found = WIN32_FIND_DATAW::default();
        link.GetPath(&mut buffer, &mut found, 0).unwrap();
        // The temp folder may come back in its long or short (8.3) spelling.
        assert!(
            text(&buffer).ends_with("app folder\\wh3mm.exe"),
            "{}",
            text(&buffer)
        );
        link.GetWorkingDirectory(&mut buffer).unwrap();
        assert!(text(&buffer).ends_with("app folder"), "{}", text(&buffer));
        let mut index = -1;
        link.GetIconLocation(&mut buffer, &mut index).unwrap();
        assert!(
            text(&buffer).ends_with("shortcut_icons\\wh2.ico"),
            "{}",
            text(&buffer)
        );
        assert_eq!(index, 0);
        link.GetDescription(&mut buffer).unwrap();
        assert_eq!(text(&buffer), "Open WH3 Mod Manager with Warhammer 2");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
