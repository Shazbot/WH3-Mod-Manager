//! Per-game shortcuts: the `--game <id>` argument they start the app with, and writing the shortcut itself (a `.lnk`
//! on Windows, a `.desktop` file on Linux) with the game's picture as its icon.
use std::path::{Path, PathBuf};

use super::games;

#[cfg(test)]
#[path = "shortcuts_tests.rs"]
mod tests;

/// The game `--game <id>` (or `--game=<id>`) asks for. A missing value or an unknown id is logged and ignored.
pub(crate) fn requested_game(args: &[String]) -> Option<String> {
    let mut args = args.iter();
    let value = loop {
        let arg = args.next()?;
        if arg == "--game" {
            break args.next().map(String::as_str).unwrap_or("");
        }
        if let Some(value) = arg.strip_prefix("--game=") {
            break value;
        }
    };
    if !games::is_supported(value) {
        log::warn!("Ignoring --game: unknown game id \"{value}\"");
        return None;
    }
    Some(value.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Location {
    Desktop,
    /// The Start menu on Windows, the applications menu on Linux.
    Menu,
}

impl Location {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "desktop" => Some(Self::Desktop),
            "menu" => Some(Self::Menu),
            _ => None,
        }
    }
}

fn icon_png(game: &str) -> Option<&'static [u8]> {
    macro_rules! icons {
        ($($id:literal),*) => {
            match game {
                $($id => Some(include_bytes!(concat!("../../../../../src/assets/game_icons/", $id, ".png")).as_slice()),)*
                _ => None,
            }
        };
    }
    icons!(
        "wh3",
        "wh2",
        "threeKingdoms",
        "attila",
        "troy",
        "pharaoh",
        "dynasties",
        "rome2",
        "shogun2",
        "thrones"
    )
}

fn shortcut_name(game: &str) -> String {
    format!("WH3 Mod Manager - {}", games::display_name(game))
}

/// An ICO file with the PNG as its only image (Windows reads PNG entries as they are).
#[cfg(any(windows, test))]
fn ico_from_png(png: &[u8]) -> Result<Vec<u8>, String> {
    // The width and height of the PNG's header chunk; 0 in an ICO entry means 256.
    let side = |at: usize| {
        let bytes = png.get(at..at + 4).ok_or("the game icon is not a PNG")?;
        match u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) {
            256 => Ok(0u8),
            size => u8::try_from(size).map_err(|_| "the game icon is too large for an ICO"),
        }
    };
    let (width, height) = (side(16)?, side(20)?);
    let size = u32::try_from(png.len()).map_err(|_| "the game icon is too large")?;
    let mut ico = vec![0, 0, 1, 0, 1, 0, width, height, 0, 0, 1, 0, 32, 0];
    ico.extend_from_slice(&size.to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(png);
    Ok(ico)
}

/// Writes the game's picture below the user data folder, so the shortcut does not depend on where the app is.
fn write_icon(user_data: &Path, game: &str) -> Result<PathBuf, String> {
    let png = icon_png(game).ok_or_else(|| format!("There is no icon for \"{game}\""))?;
    #[cfg(windows)]
    let (name, bytes) = (format!("{game}.ico"), ico_from_png(png)?);
    #[cfg(not(windows))]
    let (name, bytes) = (format!("{game}.png"), png.to_vec());
    let folder = user_data.join("shortcut_icons");
    let path = folder.join(name);
    std::fs::create_dir_all(&folder)
        .and_then(|()| std::fs::write(&path, bytes))
        .map_err(|error| format!("Could not write the icon {}: {error}", path.display()))?;
    Ok(path)
}

/// `createGameShortcut`: writes the shortcut of `game` in `location` and returns its path. Blocking.
pub(crate) fn create(user_data: &Path, game: &str, location: &str) -> Result<String, String> {
    if !games::is_supported(game) {
        return Err(format!("Unknown game \"{game}\""));
    }
    let location = Location::parse(location)
        .ok_or_else(|| format!("Unknown shortcut location \"{location}\""))?;
    let folder = platform::folder(location)?;
    let target = platform::target()?;
    write(&folder, &target, user_data, game).map(|path| path.to_string_lossy().into_owned())
}

/// Writes the shortcut into `folder`, replacing one of the same name.
fn write(folder: &Path, target: &Path, user_data: &Path, game: &str) -> Result<PathBuf, String> {
    let icon = write_icon(user_data, game)?;
    std::fs::create_dir_all(folder)
        .map_err(|error| format!("Could not create {}: {error}", folder.display()))?;
    platform::write(folder, target, &icon, game)
}

/// The text of a `.desktop` file (Desktop Entry specification).
#[cfg(any(target_os = "linux", test))]
fn desktop_entry(target: &str, icon: &str, game: &str) -> Result<String, String> {
    if [target, icon]
        .iter()
        .any(|path| path.chars().any(char::is_control))
    {
        return Err("The app folder's path has characters a shortcut cannot hold".into());
    }
    // The escape rule of every string value, applied on top of the quoting rule of `Exec`.
    let value = |text: &str| text.replace('\\', "\\\\");
    let mut quoted = String::from("\"");
    for c in target.chars() {
        match c {
            '"' | '`' | '$' | '\\' => quoted.extend(['\\', c]),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName={name}\nComment=Open WH3 Mod Manager with {display}\nExec={exec} --game {game}\nIcon={icon}\nTerminal=false\nCategories=Game;\n",
        name = shortcut_name(game),
        display = games::display_name(game),
        exec = value(&quoted),
        icon = value(icon),
    ))
}

/// The user's applications and desktop folders, from the XDG variables and `user-dirs.dirs`.
#[cfg(any(target_os = "linux", test))]
fn xdg_folder(
    location: Location,
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<PathBuf, String> {
    let absolute = |name: &str| var(name).map(PathBuf::from).filter(|path| path.has_root());
    let home = absolute("HOME").ok_or("The home folder is not known")?;
    Ok(match location {
        Location::Menu => absolute("XDG_DATA_HOME")
            .unwrap_or_else(|| home.join(".local/share"))
            .join("applications"),
        Location::Desktop => {
            let config = absolute("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
            std::fs::read_to_string(config.join("user-dirs.dirs"))
                .ok()
                .and_then(|text| user_desktop_dir(&text, &home))
                .unwrap_or_else(|| home.join("Desktop"))
        }
    })
}

/// `XDG_DESKTOP_DIR="$HOME/..."` of `user-dirs.dirs`.
#[cfg(any(target_os = "linux", test))]
fn user_desktop_dir(text: &str, home: &Path) -> Option<PathBuf> {
    let line = text
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("XDG_DESKTOP_DIR="))?;
    let quoted = line.trim().strip_prefix('"')?.strip_suffix('"')?;
    let (base, rest) = match quoted.strip_prefix("$HOME") {
        Some(rest) => (Some(home), rest.trim_start_matches('/')),
        None => (None, quoted),
    };
    let mut plain = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        plain.push(if c == '\\' { chars.next()? } else { c });
    }
    match base {
        Some(home) => Some(home.join(plain)),
        None => Some(PathBuf::from(plain)).filter(|path| path.has_root()),
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use super::Location;

    pub(super) fn folder(location: Location) -> Result<PathBuf, String> {
        super::xdg_folder(location, |name| std::env::var_os(name))
    }

    /// The launcher of the package, which starts the app beside it; the app itself in a development run.
    pub(super) fn target() -> Result<PathBuf, String> {
        match std::env::var_os("WHMM_LAUNCHER") {
            Some(launcher) => Ok(PathBuf::from(launcher)),
            None => std::env::current_exe()
                .map_err(|error| format!("Could not find the app's program: {error}")),
        }
    }

    pub(super) fn write(
        folder: &Path,
        target: &Path,
        icon: &Path,
        game: &str,
    ) -> Result<PathBuf, String> {
        let text = |path: &Path| {
            path.to_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{} is not valid UTF-8", path.display()))
        };
        let entry = super::desktop_entry(&text(target)?, &text(icon)?, game)?;
        let path = folder.join(format!("wh3mm-{game}.desktop"));
        std::fs::write(&path, entry)
            .and_then(|()| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)))
            .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
        Ok(path)
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};

    use windows::core::{Interface, GUID, HSTRING};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, SHGetKnownFolderPath, ShellLink,
        KF_FLAG_DEFAULT,
    };

    use super::Location;

    /// COM on this thread for as long as it lives. A thread already in another apartment keeps it.
    pub(super) struct Com(bool);

    impl Com {
        pub(super) fn new() -> Self {
            // SAFETY: paired with the `CoUninitialize` of `drop` when it succeeded.
            Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: this thread's initialisation succeeded, and every interface made under it is gone.
                unsafe { CoUninitialize() };
            }
        }
    }

    /// A known folder: the Desktop may be redirected (OneDrive), so it is asked for.
    pub(super) fn folder(location: Location) -> Result<PathBuf, String> {
        let id: &GUID = match location {
            Location::Desktop => &FOLDERID_Desktop,
            Location::Menu => &FOLDERID_Programs,
        };
        // SAFETY: the returned string is read and then freed with `CoTaskMemFree`, as the function requires.
        unsafe {
            let found = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)
                .map_err(|error| format!("Could not find the shortcut folder: {error}"))?;
            let path = PathBuf::from(OsString::from_wide(found.as_wide()));
            CoTaskMemFree(Some(found.as_ptr().cast_const().cast()));
            Ok(path)
        }
    }

    pub(super) fn target() -> Result<PathBuf, String> {
        std::env::current_exe()
            .map_err(|error| format!("Could not find the app's program: {error}"))
    }

    pub(super) fn write(
        folder: &Path,
        target: &Path,
        icon: &Path,
        game: &str,
    ) -> Result<PathBuf, String> {
        let path = folder.join(format!("{}.lnk", super::shortcut_name(game)));
        let description = format!(
            "Open WH3 Mod Manager with {}",
            super::games::display_name(game)
        );
        let _com = Com::new();
        // SAFETY: plain COM calls with strings that outlive them; the interfaces drop before `_com`.
        unsafe {
            (|| -> windows::core::Result<()> {
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                link.SetPath(&HSTRING::from(target))?;
                link.SetArguments(&HSTRING::from(format!("--game {game}")))?;
                if let Some(parent) = target.parent() {
                    link.SetWorkingDirectory(&HSTRING::from(parent))?;
                }
                link.SetIconLocation(&HSTRING::from(icon), 0)?;
                link.SetDescription(&HSTRING::from(description))?;
                link.cast::<IPersistFile>()?
                    .Save(&HSTRING::from(path.as_path()), true)
            })()
        }
        .map_err(|error| format!("Could not create {}: {error}", path.display()))?;
        Ok(path)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use std::path::{Path, PathBuf};

    use super::Location;

    const UNSUPPORTED: &str = "Shortcuts are not supported on this system";

    pub(super) fn folder(_location: Location) -> Result<PathBuf, String> {
        Err(UNSUPPORTED.into())
    }

    pub(super) fn target() -> Result<PathBuf, String> {
        Err(UNSUPPORTED.into())
    }

    pub(super) fn write(
        _folder: &Path,
        _target: &Path,
        _icon: &Path,
        _game: &str,
    ) -> Result<PathBuf, String> {
        Err(UNSUPPORTED.into())
    }
}
