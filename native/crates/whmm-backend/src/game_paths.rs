//! Steam discovery commands shared by the native shells.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::registry::Command;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamPathArgs {
    /// UTF-16 code units preserve Windows paths containing unpaired surrogates.
    pub path_units: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamPathResult {
    /// UTF-16 code units preserve the registry's original path spelling.
    pub path_units: Option<Vec<u16>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamInstallPathArgs {}

pub(crate) fn path_from_units(units: &[u16]) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        Some(PathBuf::from(std::ffi::OsString::from_wide(units)))
    }
    #[cfg(not(windows))]
    {
        String::from_utf16(units).ok().map(PathBuf::from)
    }
}

pub(crate) fn read_steam_library_folders(path: &PathBuf) -> Vec<String> {
    let Ok(contents) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    // The TS helper catches parse failures and then searches the install root.
    whmm_core::game_paths::parse_library_folders(&contents).unwrap_or_default()
}

pub(crate) fn steam_app_manifest_exists(path: &PathBuf) -> bool {
    // TS used fs.stat, which treats a directory as present too.
    std::fs::metadata(path).is_ok()
}

fn read_steam_last_updated(path: &PathBuf) -> String {
    let Ok(bytes) = std::fs::read(path) else {
        return r#"{"found":false}"#.to_owned();
    };
    let contents = String::from_utf8_lossy(&bytes);
    whmm_core::game_paths::parse_last_updated(&contents)
        .unwrap_or_else(|_| r#"{"found":false}"#.to_owned())
}

#[cfg(any(windows, test))]
fn install_path_from_registry_values<F>(mut read_values: F) -> Option<Vec<u16>>
where
    F: FnMut(&str) -> Result<Vec<(String, Vec<u16>)>, ()>,
{
    for key in [r"SOFTWARE\Wow6432Node\Valve\Steam", r"SOFTWARE\Valve\Steam"] {
        let Ok(values) = read_values(key) else {
            continue;
        };
        if let Some((_, value)) = values
            .iter()
            .find(|(name, value)| name == "InstallPath" && !value.is_empty())
        {
            return Some(value.clone());
        }
    }
    None
}

pub(crate) fn registry_install_path() -> Option<Vec<u16>> {
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_LOCAL_MACHINE, REG_EXPAND_SZ, REG_SZ};
        use winreg::RegKey;

        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        return install_path_from_registry_values(|path| {
            let key = hklm.open_subkey(path).map_err(|_| ())?;
            let entries = key
                .enum_values()
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| ())?;
            let values = entries
                .into_iter()
                .filter_map(|(name, value)| {
                    if name != "InstallPath"
                        || (value.vtype != REG_SZ && value.vtype != REG_EXPAND_SZ)
                    {
                        return None;
                    }
                    let mut units: Vec<u16> = value
                        .bytes
                        .chunks_exact(2)
                        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                        .collect();
                    while units.last() == Some(&0) {
                        units.pop();
                    }
                    Some((name, units))
                })
                .collect();
            Ok(values)
        });
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Reads Windows HKLM Steam InstallPath, trying Wow6432Node first.
#[specta::specta]
pub async fn steam_install_path(
    ctx: CommandContext,
    _args: SteamInstallPathArgs,
) -> Result<SteamPathResult, CommandError> {
    let path_units = ctx.backend().spawn_cpu(registry_install_path).await?;
    Ok(SteamPathResult { path_units })
}

/// Reads and parses libraryfolders.vdf; missing and invalid files produce an empty list.
#[specta::specta]
pub async fn steam_library_folders(
    ctx: CommandContext,
    args: SteamPathArgs,
) -> Result<Vec<String>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            path_from_units(&args.path_units)
                .map(|path| read_steam_library_folders(&path))
                .unwrap_or_default()
        })
        .await
}

/// Checks appmanifest presence using filesystem metadata.
#[specta::specta]
pub async fn steam_manifest_exists(
    ctx: CommandContext,
    args: SteamPathArgs,
) -> Result<bool, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            path_from_units(&args.path_units)
                .map(|path| steam_app_manifest_exists(&path))
                .unwrap_or(false)
        })
        .await
}

/// Reads AppState.LastUpdated as a JSON envelope; read/parse/missing failures match TS undefined.
#[specta::specta]
pub async fn steam_last_updated(
    ctx: CommandContext,
    args: SteamPathArgs,
) -> Result<String, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            path_from_units(&args.path_units)
                .map(|path| read_steam_last_updated(&path))
                .unwrap_or_else(|| r#"{"found":false}"#.to_owned())
        })
        .await
}

pub fn commands() -> Vec<Command> {
    collect_commands![
        steam_install_path,
        steam_library_folders,
        steam_manifest_exists,
        steam_last_updated
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_registry_uses_exact_name_nonempty_value_and_precedence() {
        let mut keys = Vec::new();
        let found = install_path_from_registry_values(|key| {
            keys.push(key.to_owned());
            match key {
                r"SOFTWARE\Wow6432Node\Valve\Steam" => Ok(vec![
                    ("installpath".into(), "wrong-case".encode_utf16().collect()),
                    (
                        "InstallPathExtra".into(),
                        "wrong-name".encode_utf16().collect(),
                    ),
                    ("InstallPath".into(), Vec::new()),
                ]),
                _ => Ok(vec![(
                    "InstallPath".into(),
                    "D:\\Steam".encode_utf16().collect(),
                )]),
            }
        });
        assert_eq!(found, Some("D:\\Steam".encode_utf16().collect()));
        assert_eq!(
            keys,
            [r"SOFTWARE\Wow6432Node\Valve\Steam", r"SOFTWARE\Valve\Steam"]
        );

        let found = install_path_from_registry_values(|key| {
            if key.contains("Wow6432Node") {
                Ok(vec![(
                    "InstallPath".into(),
                    "first".encode_utf16().collect(),
                )])
            } else {
                Ok(vec![(
                    "InstallPath".into(),
                    "second".encode_utf16().collect(),
                )])
            }
        });
        assert_eq!(found, Some("first".encode_utf16().collect()));
    }

    #[test]
    fn registry_value_keeps_unpaired_utf16_units() {
        let units = vec![b'X' as u16, b':' as u16, 0xD800];
        let found =
            install_path_from_registry_values(|_| Ok(vec![("InstallPath".into(), units.clone())]));
        assert_eq!(found, Some(units));
    }

    #[test]
    fn fake_registry_continues_after_errors_and_empty_keys() {
        let found = install_path_from_registry_values(|key| {
            if key.contains("Wow6432Node") {
                Err(())
            } else {
                Ok(Vec::new())
            }
        });
        assert_eq!(found, None);
    }

    #[test]
    fn invalid_utf8_library_file_falls_back_to_the_install_root() {
        let path = std::env::temp_dir().join(format!(
            "whmm-game-paths-invalid-utf8-{}-{}.vdf",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, b"\"libraryfolders\"\n{\n\"0\" \"C:/Steam\xFF\"\n}\n").unwrap();
        assert!(read_steam_library_folders(&path).is_empty());
        std::fs::remove_file(path).unwrap();
    }
}
