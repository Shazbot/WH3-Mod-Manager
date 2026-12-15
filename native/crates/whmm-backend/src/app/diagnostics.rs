//! Helpers of the main window that both shells share (T2a): which file a diagnostic action targets, and the byte-for-byte
//! comparison of two pack files. Electron calls them through the `app_diagnostic_path` / `app_compare_files` commands, the
//! Tauri shell through [`AppApi`]; each shell then does its own clipboard or shell work.
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Serialize;
use whmm_core::json::Json;

use super::state::AppState;
use super::AppApi;
use crate::error::CommandError;
use crate::game_log_list::find_latest_script_log;
use crate::node_fs_error::node_fs_error_message;

const COMPARISON_CHUNK_SIZE: usize = 1024 * 1024;

/// What `compareModsByteForByte` answers (`{ success, identical? | error? }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FilesComparison {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub identical: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
}

impl AppState {
    /// The current game's `gamePath` ("" when not configured).
    pub(crate) fn current_game_path(&self) -> String {
        let game = self.current_game();
        self.read(|inner| {
            inner
                .fields
                .get("gamesToGameFolderPaths")
                .and_then(|all| all.get(&game))
                .and_then(|paths| paths.get("gamePath"))
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_owned()
        })
    }

    /// `openDiagnosticPath`'s path: the app log file, its folder, or the newest `script_log_*` file of the current game.
    /// The error is the text the renderer shows. Blocking (reads the game folder).
    pub(crate) fn diagnostic_path_blocking(&self, target: &str) -> Result<String, String> {
        let log_file = || self.log().map(|log| log.path().to_path_buf()).ok_or_else(|| "The app log is not available.".to_owned());
        match target {
            "appLogFile" => Ok(log_file()?.to_string_lossy().into_owned()),
            "appLogsFolder" => {
                let file = log_file()?;
                Ok(file.parent().unwrap_or(Path::new("")).to_string_lossy().into_owned())
            }
            "latestGameScriptLog" => {
                let game_path = self.current_game_path();
                if game_path.is_empty() {
                    return Err("The game folder is not configured.".to_owned());
                }
                let folder = PathBuf::from(&game_path);
                match find_latest_script_log(&folder).map_err(|error| node_fs_error_message(&error, "scandir", &folder))? {
                    Some(path) => Ok(path.to_string_lossy().into_owned()),
                    None => Err(format!("No script_log_* files were found in {game_path}.")),
                }
            }
            _ => Err("Unknown log path target.".to_owned()),
        }
    }
}

fn read_full(file: &mut File, buffer: &mut [u8], path: &Path) -> Result<usize, String> {
    let mut total = 0;
    while total < buffer.len() {
        match file.read(&mut buffer[total..]) {
            Ok(0) => break,
            Ok(read) => total += read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(node_fs_error_message(&error, "read", path)),
        }
    }
    Ok(total)
}

/// `src/utility/fileComparison.ts`: both must be files (links followed), sizes equal, then the bytes in 1 MiB chunks. A file that
/// shrinks while it is compared is not identical; one that grows is compared only up to the size seen first.
pub(crate) fn compare_files_blocking(first: &Path, second: &Path) -> Result<bool, String> {
    let stat = |path: &Path| fs::metadata(path).map_err(|error| node_fs_error_message(&error, "stat", path));
    let (first_stat, second_stat) = (stat(first)?, stat(second)?);
    if !first_stat.is_file() || !second_stat.is_file() {
        return Err("Both comparison paths must be files.".to_owned());
    }
    let size = first_stat.len();
    if size != second_stat.len() {
        return Ok(false);
    }
    if size == 0 {
        return Ok(true);
    }
    let open = |path: &Path| File::open(path).map_err(|error| node_fs_error_message(&error, "open", path));
    let (mut first_file, mut second_file) = (open(first)?, open(second)?);
    let length = (size as usize).min(COMPARISON_CHUNK_SIZE);
    let (mut first_buffer, mut second_buffer) = (vec![0u8; length], vec![0u8; length]);
    let mut position = 0u64;
    while position < size {
        let chunk = ((size - position) as usize).min(length);
        let first_read = read_full(&mut first_file, &mut first_buffer[..chunk], first)?;
        let second_read = read_full(&mut second_file, &mut second_buffer[..chunk], second)?;
        if first_read != chunk || second_read != chunk || first_buffer[..chunk] != second_buffer[..chunk] {
            return Ok(false);
        }
        position += chunk as u64;
    }
    Ok(true)
}

pub(crate) fn write_text_blocking(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|error| node_fs_error_message(&error, "open", path))
}

impl AppApi<'_> {
    /// The path an `openDiagnosticPath` action targets (`Err` is the renderer's error text).
    pub async fn diagnostic_path(&self, target: &str) -> Result<String, String> {
        let state = self.state().clone();
        let target = target.to_owned();
        self.backend
            .spawn_cpu(move || state.diagnostic_path_blocking(&target))
            .await
            .map_err(|error: CommandError| error.message)?
    }

    /// `compareModsByteForByte`.
    pub async fn compare_files(&self, first: &str, second: &str) -> FilesComparison {
        let (first, second) = (PathBuf::from(first), PathBuf::from(second));
        let outcome = self
            .backend
            .spawn_cpu(move || compare_files_blocking(&first, &second))
            .await
            .map_err(|error| error.message)
            .and_then(|result| result);
        match outcome {
            Ok(identical) => FilesComparison { success: true, identical: Some(identical), error: None },
            Err(error) => FilesComparison { success: false, identical: None, error: Some(error) },
        }
    }

    /// `fs.promises.writeFile(path, text, "utf8")` for a report the user picked a path for (`Err` is Node's error text).
    pub async fn write_text_file(&self, path: &str, text: String) -> Result<(), String> {
        let path = PathBuf::from(path);
        self.backend.spawn_cpu(move || write_text_blocking(&path, &text)).await
            .map_err(|error| error.message)?
    }

    /// A line for the main window's log panel (`handleLog`).
    pub fn send_handle_log(&self, message: &str) {
        self.state().send_to_main("handleLog", &message);
    }
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;
