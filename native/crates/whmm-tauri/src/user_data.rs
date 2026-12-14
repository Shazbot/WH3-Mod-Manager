//! Where the Tauri shell keeps its data. Release builds use the same folder as the Electron app
//! (`%APPDATA%\wh3mm`, `$XDG_CONFIG_HOME/wh3mm`, `~/Library/Application Support/wh3mm`) so config and caches stay
//! shared. `WHMM_USER_DATA` overrides it everywhere. Dev builds (`tauri dev`, or a binary built without the
//! `custom-protocol` feature) use a separate folder and never the real one.
use std::ffi::OsString;
use std::path::PathBuf;

/// Name of the override variable.
pub const USER_DATA_ENV: &str = "WHMM_USER_DATA";
/// Folder name of the real app data (the npm package name, as Electron resolves it).
pub const APP_FOLDER: &str = "wh3mm";
/// Dev-build folder name (never the real one).
pub const DEV_FOLDER: &str = "wh3mm-tauri-dev";

/// The operating systems the folder rules distinguish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Mac,
    Linux,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::Mac
        } else {
            Platform::Linux
        }
    }
}

/// Resolves the user data folder from an environment lookup (injected for tests).
pub fn resolve(env: &dyn Fn(&str) -> Option<OsString>, platform: Platform, is_dev: bool) -> PathBuf {
    let get = |name: &str| env(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(over) = get(USER_DATA_ENV) {
        return over;
    }
    let home = || get("HOME").or_else(|| get("USERPROFILE")).unwrap_or_else(std::env::temp_dir);
    // (roaming base for the real folder, local base for the dev folder)
    let (roaming, local) = match platform {
        Platform::Windows => {
            let roaming = get("APPDATA").unwrap_or_else(|| home().join("AppData").join("Roaming"));
            let local = get("LOCALAPPDATA").unwrap_or_else(|| home().join("AppData").join("Local"));
            (roaming, local)
        }
        Platform::Mac => {
            let base = home().join("Library").join("Application Support");
            (base.clone(), base)
        }
        Platform::Linux => (
            get("XDG_CONFIG_HOME").unwrap_or_else(|| home().join(".config")),
            get("XDG_DATA_HOME").unwrap_or_else(|| home().join(".local").join("share")),
        ),
    };
    if is_dev {
        local.join(DEV_FOLDER)
    } else {
        roaming.join(APP_FOLDER)
    }
}

/// Managed Tauri state holding the resolved folder.
pub struct UserDataDir(pub PathBuf);

/// `resolve` against the process environment.
pub fn resolve_current(is_dev: bool) -> PathBuf {
    resolve(&|name| std::env::var_os(name), Platform::current(), is_dev)
}

/// WebView2's profile folder, under the user data folder (so it never lands in `%LOCALAPPDATA%\<identifier>`).
pub fn webview_data_dir(user_data: &std::path::Path) -> PathBuf {
    user_data.join("webview2")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn override_wins_in_every_mode() {
        let e = env(&[("WHMM_USER_DATA", "X:\\tmp\\ud"), ("APPDATA", "C:\\Roaming")]);
        for dev in [true, false] {
            assert_eq!(resolve(&e, Platform::Windows, dev), PathBuf::from("X:\\tmp\\ud"));
        }
    }

    #[test]
    fn empty_override_is_ignored() {
        let e = env(&[("WHMM_USER_DATA", ""), ("APPDATA", "C:\\Roaming")]);
        assert_eq!(resolve(&e, Platform::Windows, false), PathBuf::from("C:\\Roaming").join("wh3mm"));
    }

    #[test]
    fn release_uses_the_electron_folder_dev_does_not() {
        let e = env(&[("APPDATA", "C:\\Roaming"), ("LOCALAPPDATA", "C:\\Local")]);
        assert_eq!(resolve(&e, Platform::Windows, false), PathBuf::from("C:\\Roaming").join("wh3mm"));
        let dev = resolve(&e, Platform::Windows, true);
        assert_eq!(dev, PathBuf::from("C:\\Local").join("wh3mm-tauri-dev"));
        assert!(!dev.starts_with("C:\\Roaming"));
    }

    #[test]
    fn linux_and_mac_folders() {
        let e = env(&[("HOME", "/home/u")]);
        assert_eq!(resolve(&e, Platform::Linux, false), PathBuf::from("/home/u/.config/wh3mm"));
        assert_eq!(resolve(&e, Platform::Linux, true), PathBuf::from("/home/u/.local/share/wh3mm-tauri-dev"));
        assert_eq!(
            resolve(&e, Platform::Mac, false),
            PathBuf::from("/home/u/Library/Application Support/wh3mm")
        );
        let xdg = env(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/cfg")]);
        assert_eq!(resolve(&xdg, Platform::Linux, false), PathBuf::from("/cfg/wh3mm"));
    }

    #[test]
    fn webview_folder_is_inside_user_data() {
        assert_eq!(webview_data_dir(std::path::Path::new("/ud")), PathBuf::from("/ud/webview2"));
    }
}
