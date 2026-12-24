//! Config file I/O (C4): raw reads and safe writes of the config text and the backup copies. TypeScript keeps the
//! JSON parse, migration, payloads, the write queue, retries and the read classification (`src/config/appConfigIo.ts`).
//! Paths are UTF-16 units like the Steam commands so odd Windows paths survive.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::game_paths::path_from_units;
use crate::registry::Command;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConfigPathArgs {
    pub path_units: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConfigWriteArgs {
    pub path_units: Vec<u16>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConfigCopyArgs {
    pub source_units: Vec<u16>,
    pub destination_units: Vec<u16>,
}

/// `missing` is exactly Node's ENOENT/ENOTDIR (Windows: file/path not found); every other failure is `unreadable`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum ConfigReadResult {
    Ok { text: String },
    Missing,
    Unreadable { code: Option<String>, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum ConfigWriteResult {
    Ok,
    Error { code: Option<String>, message: String },
}

fn is_missing(error: &io::Error) -> bool {
    let Some(code) = error.raw_os_error() else {
        return error.kind() == io::ErrorKind::NotFound;
    };
    #[cfg(windows)]
    {
        // libuv's mapping of the "no such file" family to ENOENT (what Node reports as missing).
        matches!(code, 2 | 3 | 15 | 53 | 67 | 123 | 161 | 267)
    }
    #[cfg(not(windows))]
    {
        matches!(code, 2 | 20) // ENOENT, ENOTDIR
    }
}

/// A Node-style code name where one is obvious, else `OS_<n>`.
pub(crate) fn error_code(error: &io::Error) -> Option<String> {
    #[cfg(windows)]
    if let Some(name) = match error.raw_os_error() {
        Some(32 | 33) => Some("EBUSY"),
        Some(5) => Some("EACCES"),
        Some(80 | 183) => Some("EEXIST"),
        Some(112 | 39) => Some("ENOSPC"),
        _ => None,
    } {
        return Some(name.to_owned());
    }
    match error.kind() {
        io::ErrorKind::NotFound => Some("ENOENT".to_owned()),
        io::ErrorKind::PermissionDenied => Some("EACCES".to_owned()),
        io::ErrorKind::AlreadyExists => Some("EEXIST".to_owned()),
        _ => error.raw_os_error().map(|code| format!("OS_{code}")),
    }
}

pub(crate) fn read_config_file(path: &Path) -> ConfigReadResult {
    match std::fs::read(path) {
        // Node's `readFile(path, "utf8")`: BOM kept, each invalid sequence becomes U+FFFD (maximal subpart rule).
        Ok(bytes) => ConfigReadResult::Ok { text: String::from_utf8_lossy(&bytes).into_owned() },
        Err(error) if is_missing(&error) => ConfigReadResult::Missing,
        Err(_) if path.is_dir() => ConfigReadResult::Unreadable {
            // Windows reports "access denied" for a folder; Node says EISDIR, and so do the messages users see
            code: Some("EISDIR".to_owned()),
            message: "EISDIR: illegal operation on a directory, read".to_owned(),
        },
        Err(error) => ConfigReadResult::Unreadable { code: error_code(&error), message: error.to_string() },
    }
}

fn write_config_file(path: &Path, text: &str) -> ConfigWriteResult {
    match whmm_core::fs_safe::write_file_safely(path, text.as_bytes()) {
        Ok(()) => ConfigWriteResult::Ok,
        Err(error) => ConfigWriteResult::Error { code: error_code(&error), message: error.to_string() },
    }
}

fn unreadable_path() -> String {
    "The path is not valid on this platform".to_owned()
}

/// Reads the config text. Never throws for a file problem; the result carries it.
#[specta::specta]
pub async fn config_read_file(ctx: CommandContext, args: ConfigPathArgs) -> Result<ConfigReadResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || match path_from_units(&args.path_units) {
            Some(path) => read_config_file(&path),
            None => ConfigReadResult::Unreadable { code: None, message: unreadable_path() },
        })
        .await
}

/// Safe write: unique temp beside the target, fsync, rename over the target.
#[specta::specta]
pub async fn config_write_file(ctx: CommandContext, args: ConfigWriteArgs) -> Result<ConfigWriteResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || match path_from_units(&args.path_units) {
            Some(path) => write_config_file(&path, &args.text),
            None => ConfigWriteResult::Error { code: None, message: unreadable_path() },
        })
        .await
}

fn copy_paths(args: &ConfigCopyArgs) -> Option<(PathBuf, PathBuf)> {
    Some((path_from_units(&args.source_units)?, path_from_units(&args.destination_units)?))
}

/// Copies `source` to `destination` unless it exists (`false`). A failure is a `CommandError` whose code is the OS code.
#[specta::specta]
pub async fn config_copy_if_absent(ctx: CommandContext, args: ConfigCopyArgs) -> Result<bool, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let (source, destination) =
                copy_paths(&args).ok_or_else(|| CommandError::new("INVALID_PATH", unreadable_path()))?;
            whmm_core::fs_safe::copy_if_absent(&source, &destination)
                .map_err(|error| CommandError::new(error_code(&error).unwrap_or_else(|| "IO".to_owned()), error.to_string()))
        })
        .await?
}

pub fn commands() -> Vec<Command> {
    collect_commands![config_read_file, config_write_file, config_copy_if_absent]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "whmm-config-io-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut out: Vec<String> =
            fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        out.sort();
        out
    }

    #[test]
    fn read_returns_text_missing_and_unreadable() {
        let dir = temp_dir("read");
        let file = dir.join("config.json");
        fs::write(&file, "{\"a\":1}").unwrap();
        assert_eq!(read_config_file(&file), ConfigReadResult::Ok { text: "{\"a\":1}".into() });
        assert_eq!(read_config_file(&dir.join("nope.json")), ConfigReadResult::Missing);
        // a parent that is a file: ENOTDIR on unix, "path not found" on Windows
        assert_eq!(read_config_file(&file.join("child.json")), ConfigReadResult::Missing);
        // a directory named config.json is unreadable, never missing
        let folder = dir.join("config.json.d");
        fs::create_dir(&folder).unwrap();
        let ConfigReadResult::Unreadable { code, message } = read_config_file(&folder) else {
            panic!("a folder must be unreadable");
        };
        assert_eq!(code.as_deref(), Some("EISDIR"));
        assert!(message.contains("EISDIR"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn empty_file_is_ok_text_and_the_empty_rule_stays_in_typescript() {
        let dir = temp_dir("empty");
        let file = dir.join("config.json");
        fs::write(&file, "").unwrap();
        assert_eq!(read_config_file(&file), ConfigReadResult::Ok { text: String::new() });
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn decoding_keeps_the_bom_and_replaces_invalid_sequences() {
        let dir = temp_dir("decode");
        let file = dir.join("config.json");
        fs::write(&file, b"\xEF\xBB\xBF{\"a\":\"\xC3\xA9\"}").unwrap();
        assert_eq!(read_config_file(&file), ConfigReadResult::Ok { text: "\u{FEFF}{\"a\":\"é\"}".into() });
        fs::write(&file, b"a\xFFb\xE2\x82c\x80d").unwrap();
        assert_eq!(read_config_file(&file), ConfigReadResult::Ok { text: "a\u{FFFD}b\u{FFFD}c\u{FFFD}d".into() });
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn write_replaces_the_target_and_leaves_no_temp() {
        let dir = temp_dir("write");
        let file = dir.join("config.json");
        assert_eq!(write_config_file(&file, "one"), ConfigWriteResult::Ok);
        assert_eq!(write_config_file(&file, "two ü"), ConfigWriteResult::Ok);
        assert_eq!(fs::read_to_string(&file).unwrap(), "two ü");
        assert_eq!(names(&dir), ["config.json"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn write_error_carries_code_and_message_and_keeps_the_target() {
        let dir = temp_dir("writeerr");
        // the target is a directory: the rename over it fails, the temp is removed
        let target = dir.join("config.json");
        fs::create_dir(&target).unwrap();
        let ConfigWriteResult::Error { message, .. } = write_config_file(&target, "x") else {
            panic!("expected an error");
        };
        assert!(!message.is_empty());
        assert!(target.is_dir());
        assert_eq!(names(&dir), ["config.json"]);
        // a missing folder
        let ConfigWriteResult::Error { code, .. } = write_config_file(&dir.join("gone").join("config.json"), "x") else {
            panic!("expected an error");
        };
        assert_eq!(code.as_deref(), Some("ENOENT"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn copy_if_absent_command_logic() {
        let dir = temp_dir("copy");
        let source = dir.join("config.json");
        fs::write(&source, "A").unwrap();
        let args = ConfigCopyArgs {
            source_units: source.to_string_lossy().encode_utf16().collect(),
            destination_units: dir.join("b.json").to_string_lossy().encode_utf16().collect(),
        };
        let (s, d) = copy_paths(&args).unwrap();
        assert!(whmm_core::fs_safe::copy_if_absent(&s, &d).unwrap());
        assert!(!whmm_core::fs_safe::copy_if_absent(&s, &d).unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unpaired_surrogates_never_reach_the_filesystem_on_unix() {
        #[cfg(not(windows))]
        assert!(path_from_units(&[b'a' as u16, 0xD800]).is_none());
        #[cfg(windows)]
        assert!(path_from_units(&[b'a' as u16, 0xD800]).is_some());
    }
}
