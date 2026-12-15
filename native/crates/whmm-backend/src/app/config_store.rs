//! Config file I/O of the app state: classifying a read (`readAppConfig`), the invalid-file backup and the write queue
//! (`writeAppConfig`: unique temp file, fsync, rename; retries after 100/300/1000 ms; the version backup and the
//! `config_backup_pre_rust.json` copy once per run; the legacy copy next to the executable on Windows).
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use whmm_core::json::Json;

use super::config;
use super::log::{local_time, now_ms};
use super::state::AppState;
use crate::config_io::{error_code, read_config_file, ConfigReadResult};

const CONFIG_FILE: &str = "config.json";
const DEFAULT_RETRY_DELAYS_MS: [u64; 3] = [100, 300, 1000];

#[derive(Default)]
struct Queue {
    pending_json: Option<String>,
    last_written_json: Option<String>,
    requested: u64,
    completed: u64,
    blocked: Option<String>,
    user_data_config_read_ok: bool,
    has_written_version_backup: bool,
    has_handled_pre_port_backup: bool,
    reported_failure_streak: bool,
    active: bool,
    last_round_failed: bool,
    retry_delays_ms: Option<Vec<u64>>,
}

/// The write queue of `config.json`. One round runs on its own thread at a time.
#[derive(Default)]
pub(crate) struct ConfigIo {
    queue: Mutex<Queue>,
    changed: Condvar,
}

/// How a read of the stored config went.
#[derive(Debug)]
pub(crate) enum ReadResult {
    Ok { config: Json, path: PathBuf },
    /// No file (or an empty one, which an interrupted old write leaves): the first-run flow.
    Missing,
    /// Read failed, or an invalid file could not be backed up. Saves are blocked.
    Unreadable { path: PathBuf, error: String },
    /// Not JSON or not migratable. The file was copied to `backup_path`; saves work.
    Invalid { path: PathBuf, error: String, backup_path: PathBuf },
}

impl ConfigIo {
    fn q(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn block(&self, reason: &str) {
        self.q().blocked = Some(reason.to_owned());
    }

    pub(crate) fn is_blocked(&self) -> bool {
        self.q().blocked.is_some()
    }

    /// `setStartingConfig`: what is on disk now, so an identical first payload is not written again.
    pub(crate) fn set_starting_json(&self, json: String, user_data_config_read_ok: bool) {
        let mut queue = self.q();
        queue.last_written_json = Some(json);
        queue.user_data_config_read_ok = user_data_config_read_ok;
    }

    #[cfg(test)]
    pub(crate) fn set_retry_delays(&self, delays: Vec<u64>) {
        self.q().retry_delays_ms = Some(delays);
    }

    #[cfg(test)]
    pub(crate) fn has_pending(&self) -> bool {
        let queue = self.q();
        queue.blocked.is_none() && (queue.completed < queue.requested || queue.active)
    }

    /// The tail of `writeAppConfig`: queues `json` unless it equals the newest pending (else last written) text.
    pub(crate) fn enqueue(&self, state: &Arc<AppState>, json: String) {
        {
            let mut queue = self.q();
            if queue.blocked.is_some() {
                return;
            }
            if Some(&json) == queue.pending_json.as_ref().or(queue.last_written_json.as_ref()) {
                // an identical payload that failed to write earlier is retried by this save
                if queue.pending_json.is_none() {
                    return;
                }
            } else {
                queue.pending_json = Some(json);
                queue.requested += 1;
            }
        }
        self.kick(state);
    }

    fn kick(&self, state: &Arc<AppState>) {
        {
            let mut queue = self.q();
            if queue.active {
                return;
            }
            queue.active = true;
            queue.last_round_failed = false;
        }
        let state = state.clone();
        let spawned = std::thread::Builder::new().name("whmm-config-writer".into()).spawn({
            let state = state.clone();
            move || state.config_io.run_round(&state)
        });
        if let Err(error) = spawned {
            eprintln!("whmm: could not start the config writer: {error}");
            self.q().active = false;
        }
    }

    /// One round: writes until what was requested has landed, stops on the first failed attempt series.
    fn run_round(&self, state: &Arc<AppState>) {
        let mut round_failed = false;
        loop {
            let (revision, json) = {
                let queue = self.q();
                if queue.completed >= queue.requested || queue.blocked.is_some() {
                    break;
                }
                match queue.pending_json.clone() {
                    Some(json) => (queue.requested, json),
                    None => break,
                }
            };
            if !self.write_with_retries(state, &json) {
                round_failed = true;
                break;
            }
            let mut queue = self.q();
            queue.reported_failure_streak = false;
            queue.completed = revision;
            queue.last_written_json = Some(json);
            if queue.completed == queue.requested {
                queue.pending_json = None;
            }
        }
        let again = {
            let mut queue = self.q();
            queue.active = false;
            queue.last_round_failed = round_failed;
            self.changed.notify_all();
            !round_failed && queue.blocked.is_none() && queue.completed < queue.requested
        };
        if again {
            self.kick(state);
        }
    }

    fn write_with_retries(&self, state: &Arc<AppState>, json: &str) -> bool {
        let delays = self.q().retry_delays_ms.clone().unwrap_or_else(|| DEFAULT_RETRY_DELAYS_MS.to_vec());
        for attempt in 0..=delays.len() {
            if self.is_blocked() {
                return false;
            }
            match persist_snapshot(state, json) {
                Ok(()) => return true,
                Err(error) => {
                    log::error!("Failed to write app config (attempt {}): {error}", attempt + 1);
                    if attempt == delays.len() {
                        let first = {
                            let mut queue = self.q();
                            !std::mem::replace(&mut queue.reported_failure_streak, true)
                        };
                        if first {
                            state.report_config_problem(&[format!(
                                "Could not save the app config: {error}. Changes are kept and will be retried."
                            )]);
                        }
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(delays[attempt]));
                }
            }
        }
        false
    }

    /// `flushAppConfigWrites`: waits for a running round and runs one more for what is still pending. Blocking.
    pub(crate) fn flush(&self, state: &Arc<AppState>) {
        let mut queue = self.q();
        let had_active = queue.active;
        while queue.active {
            queue = self.changed.wait(queue).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        if had_active && queue.last_round_failed {
            return;
        }
        let needs_round = queue.completed < queue.requested && queue.blocked.is_none();
        drop(queue);
        if needs_round {
            self.kick(state);
            let mut queue = self.q();
            while queue.active {
                queue = self.changed.wait(queue).unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
    }
}

fn config_dirs(state: &AppState) -> Option<(PathBuf, PathBuf)> {
    let facts = state.facts()?;
    Some((PathBuf::from(facts.user_data_dir), PathBuf::from(facts.exe_dir)))
}

fn io_error(error: std::io::Error) -> String {
    match error_code(&error) {
        Some(code) => format!("{code}: {error}"),
        None => error.to_string(),
    }
}

fn persist_snapshot(state: &Arc<AppState>, json: &str) -> Result<(), String> {
    let (user_data, exe_dir) = config_dirs(state).ok_or("the app state is not initialised")?;
    let facts = state.facts().ok_or("the app state is not initialised")?;
    let version_backup_name = format!("config_backup_v{}.json", facts.app_version);
    let config_io = &state.config_io;
    let (is_writing_version_backup, needs_pre_port) = {
        let mut queue = config_io.q();
        let pre = !std::mem::replace(&mut queue.has_handled_pre_port_backup, true);
        (!queue.has_written_version_backup, pre && queue.user_data_config_read_ok)
    };
    let config_path = user_data.join(CONFIG_FILE);
    // Rollback copy of the config the previous app version left, taken once, before this run's first write. It is
    // never overwritten, so it keeps the oldest readable config.
    if needs_pre_port {
        if let Err(error) = whmm_core::fs_safe::copy_if_absent(&config_path, &user_data.join("config_backup_pre_rust.json")) {
            log::error!("Failed to write config_backup_pre_rust.json: {error}");
        }
    }
    if is_writing_version_backup {
        // A rollback copy must not stop the real save.
        if let Err(error) = whmm_core::fs_safe::write_file_safely(&user_data.join(&version_backup_name), json.as_bytes()) {
            log::error!("Failed to write the version config backup: {error}");
        }
    }
    whmm_core::fs_safe::write_file_safely(&config_path, json.as_bytes()).map_err(io_error)?;
    if is_writing_version_backup {
        config_io.q().has_written_version_backup = true;
    }
    if cfg!(windows) && !facts.exe_dir.is_empty() {
        // The legacy executable-directory copy for Windows installs that depend on it. Best effort.
        let legacy = || -> std::io::Result<()> {
            if is_writing_version_backup {
                whmm_core::fs_safe::write_file_safely(&exe_dir.join(&version_backup_name), json.as_bytes())?;
            }
            whmm_core::fs_safe::write_file_safely(&exe_dir.join(CONFIG_FILE), json.as_bytes())
        };
        if let Err(error) = legacy() {
            log::info!("{error}");
        }
    }
    Ok(())
}

fn timestamp_for_file_name(at_ms: i64) -> String {
    let t = local_time(at_ms);
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second)
}

/// Copies a bad config byte for byte next to the original as `config_invalid_<timestamp>.json`, never overwriting one.
fn back_up_invalid_config(file: &Path, at_ms: i64) -> Result<PathBuf, String> {
    let folder = file.parent().ok_or("the config has no folder")?;
    let stamp = timestamp_for_file_name(at_ms);
    for attempt in 0..1000 {
        let suffix = if attempt == 0 { String::new() } else { format!("_{attempt}") };
        let backup = folder.join(format!("config_invalid_{stamp}{suffix}.json"));
        match whmm_core::fs_safe::copy_if_absent(file, &backup) {
            Ok(true) => return Ok(backup),
            Ok(false) => continue,
            Err(error) => return Err(io_error(error)),
        }
    }
    Err(format!("Could not find a free backup name for {}", file.display()))
}

fn read_text(path: &Path) -> Result<Option<String>, (Option<String>, String)> {
    match read_config_file(path) {
        ConfigReadResult::Ok { text } if text.is_empty() => Ok(None),
        ConfigReadResult::Ok { text } => Ok(Some(text)),
        ConfigReadResult::Missing => Ok(None),
        ConfigReadResult::Unreadable { code, message } => Err((code, message)),
    }
}

/// `readAppConfig`: reads and classifies. The exe-directory copy is used only when the userData file is missing.
pub(crate) fn read_app_config(state: &Arc<AppState>) -> ReadResult {
    let Some((user_data, exe_dir)) = config_dirs(state) else {
        return ReadResult::Unreadable { path: PathBuf::new(), error: "the app state is not initialised".into() };
    };
    let user_data_path = user_data.join(CONFIG_FILE);
    let mut config_path = user_data_path.clone();
    let mut read = read_text(&user_data_path);
    if matches!(read, Ok(None)) && !exe_dir.as_os_str().is_empty() {
        config_path = exe_dir.join(CONFIG_FILE);
        read = read_text(&config_path);
    }
    let text = match read {
        Ok(None) => return ReadResult::Missing,
        Ok(Some(text)) => text,
        Err((_, message)) => {
            state.config_io.block(&format!("{} is unreadable: {message}", config_path.display()));
            return ReadResult::Unreadable { path: config_path, error: message };
        }
    };
    log::info!("read app config from: {}", config_path.display());
    let parsed = Json::parse(&text).map_err(|e| e.to_string()).and_then(config::migrate_app_config);
    match parsed {
        Ok(config) => {
            state.config_io.q().user_data_config_read_ok = config_path == user_data_path;
            ReadResult::Ok { config, path: config_path }
        }
        Err(error) => match back_up_invalid_config(&config_path, now_ms()) {
            Ok(backup_path) => ReadResult::Invalid { path: config_path, error, backup_path },
            Err(backup_error) => {
                let message = format!("{error}; backing it up failed: {backup_error}");
                state.config_io.block(&format!("{} is invalid and could not be backed up: {message}", config_path.display()));
                ReadResult::Unreadable { path: config_path, error: message }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::test_support::*;

    fn ready_state(tag: &str) -> (Arc<AppState>, PathBuf) {
        let dir = temp_dir(tag);
        let (state, _) = state();
        let state = Arc::new(state);
        state.init_for_test(&dir, true, true);
        (state, dir)
    }

    fn wait_for(condition: impl Fn() -> bool) {
        for _ in 0..400 {
            if condition() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out");
    }

    #[test]
    fn classifies_missing_empty_valid_and_invalid_files() {
        let (state, dir) = ready_state("classify");
        assert!(matches!(read_app_config(&state), ReadResult::Missing));
        std::fs::write(dir.join("config.json"), "").unwrap();
        assert!(matches!(read_app_config(&state), ReadResult::Missing), "an empty file is a missing one");
        std::fs::write(dir.join("config.json"), r#"{"configVersion":3,"currentGame":"wh2"}"#).unwrap();
        match read_app_config(&state) {
            ReadResult::Ok { config, path } => {
                assert_eq!(path, dir.join("config.json"));
                assert_eq!(config.get("currentGame"), Some(&Json::from("wh2")));
                assert_eq!(config.get("configVersion"), Some(&Json::Num(3.0)));
            }
            other => panic!("{other:?}"),
        }
        std::fs::write(dir.join("config.json"), "{not json").unwrap();
        match read_app_config(&state) {
            ReadResult::Invalid { backup_path, .. } => {
                assert!(backup_path.file_name().unwrap().to_string_lossy().starts_with("config_invalid_"));
                assert_eq!(std::fs::read_to_string(&backup_path).unwrap(), "{not json");
            }
            other => panic!("{other:?}"),
        }
        assert!(!state.config_io.is_blocked(), "an invalid file does not block saves");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unreadable_config_blocks_every_write() {
        let (state, dir) = ready_state("unreadable");
        std::fs::create_dir_all(dir.join("config.json")).unwrap(); // a folder where the file should be
        assert!(matches!(read_app_config(&state), ReadResult::Unreadable { .. }));
        assert!(state.config_io.is_blocked());
        state.config_io.enqueue(&state, "{}".into());
        assert!(!state.config_io.has_pending());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn writes_the_config_a_version_backup_and_a_pre_rust_copy_once() {
        let (state, dir) = ready_state("write");
        std::fs::write(dir.join("config.json"), r#"{"old":true}"#).unwrap();
        state.config_io.set_starting_json(r#"{"old":true}"#.into(), true);
        state.config_io.enqueue(&state, r#"{"a":1}"#.into());
        wait_for(|| !state.config_io.has_pending());
        assert_eq!(std::fs::read_to_string(dir.join("config.json")).unwrap(), r#"{"a":1}"#);
        assert_eq!(std::fs::read_to_string(dir.join("config_backup_pre_rust.json")).unwrap(), r#"{"old":true}"#);
        assert_eq!(std::fs::read_to_string(dir.join("config_backup_v9.9.9.json")).unwrap(), r#"{"a":1}"#);
        state.config_io.enqueue(&state, r#"{"a":2}"#.into());
        wait_for(|| !state.config_io.has_pending());
        assert_eq!(std::fs::read_to_string(dir.join("config.json")).unwrap(), r#"{"a":2}"#);
        assert_eq!(
            std::fs::read_to_string(dir.join("config_backup_v9.9.9.json")).unwrap(),
            r#"{"a":1}"#,
            "the version backup is written once per run"
        );
        assert_eq!(std::fs::read_to_string(dir.join("config_backup_pre_rust.json")).unwrap(), r#"{"old":true}"#);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_identical_payload_is_not_written_again() {
        let (state, dir) = ready_state("same");
        state.config_io.set_starting_json(r#"{"a":1}"#.into(), false);
        state.config_io.enqueue(&state, r#"{"a":1}"#.into());
        assert!(!state.config_io.has_pending());
        assert!(!dir.join("config.json").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failing_write_stays_pending_reports_once_and_a_later_save_retries() {
        let (state, dir) = ready_state("retry");
        state.config_io.set_retry_delays(vec![1, 1]);
        std::fs::create_dir_all(dir.join("config.json")).unwrap(); // the target is a folder: the rename fails
        state.config_io.enqueue(&state, r#"{"a":1}"#.into());
        wait_for(|| state.config_io.q().last_round_failed && !state.config_io.q().active);
        assert!(state.config_io.has_pending(), "the save stays pending after a failed round");
        std::fs::remove_dir_all(dir.join("config.json")).unwrap();
        state.config_io.enqueue(&state, r#"{"a":1}"#.into()); // identical to the pending one: retried
        wait_for(|| !state.config_io.has_pending());
        assert_eq!(std::fs::read_to_string(dir.join("config.json")).unwrap(), r#"{"a":1}"#);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn flush_waits_for_the_pending_write() {
        let (state, dir) = ready_state("flush");
        state.config_io.enqueue(&state, r#"{"a":1}"#.into());
        state.config_io.flush(&state);
        assert_eq!(std::fs::read_to_string(dir.join("config.json")).unwrap(), r#"{"a":1}"#);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
