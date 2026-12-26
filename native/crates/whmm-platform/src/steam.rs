//! Where Steam is installed: the conventional roots and what the Windows registry records.
use std::path::{Path, PathBuf};

/// The paths without repeats, in their first order.
pub fn unique(paths: Vec<PathBuf>) -> Vec<PathBuf> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
