//! The app shell state (T1): platform facts, the versioned `AppState`, the app log file and the game-running poll.
//! Shells call [`AppApi`] (`Backend::app()`); Electron also reaches it through the `app_*` backend commands and the two
//! synchronous napi functions of `whmm-node`.
pub mod commands;
pub mod log;
pub mod platform;
mod poll;
pub mod state;

use std::sync::Arc;

use crate::backend::Backend;
use crate::error::CommandError;
use crate::log_bridge::LogSink;
pub use state::{AppStateDelta, PlatformFacts};

pub(crate) use state::AppState;

/// The shells' door into the app state.
pub struct AppApi<'a> {
    backend: &'a Backend,
}

impl Backend {
    pub fn app(&self) -> AppApi<'_> {
        AppApi { backend: self }
    }
}

impl AppApi<'_> {
    /// Records the platform facts and returns the snapshot JSON (`{ version, changes }`). Once per process, first thing.
    pub fn state_init(&self, facts: PlatformFacts) -> Result<String, CommandError> {
        let snapshot = self.backend.shared.app.init(facts)?;
        serde_json::to_string(&snapshot).map_err(|e| CommandError::internal(e.to_string()))
    }

    /// [`Self::state_init`] from the facts JSON (the napi entry).
    pub fn state_init_json(&self, facts_json: &str) -> Result<String, CommandError> {
        let facts: PlatformFacts = serde_json::from_str(facts_json)
            .map_err(|e| CommandError::invalid_args(format!("invalid platform facts: {e}")))?;
        self.state_init(facts)
    }

    /// `sendApiExists`: start-up facts to the main window and the game poll (needs a tokio runtime).
    pub fn send_api_exists(&self) -> Result<(), CommandError> {
        self.backend.shared.app.send_api_exists()?;
        poll::start(self.backend)
    }

    pub fn renderer_main_mounted(&self) {
        self.backend.shared.app.renderer_main_mounted();
    }

    /// Writes one log record (`level` is an electron-log level, `at_ms` the epoch milliseconds of the call).
    pub fn log_write(&self, level: &str, at_ms: i64, text: &str) {
        if let Some(log) = self.backend.shared.app.log() {
            log.write(level, at_ms, text);
        }
    }

    pub fn log_write_now(&self, level: &str, text: &str) {
        if let Some(log) = self.backend.shared.app.log() {
            log.write_now(level, text);
        }
    }

    pub fn log_path(&self) -> Option<std::path::PathBuf> {
        self.backend.shared.app.log().map(|log| log.path().to_path_buf())
    }

    /// A `log` bridge sink that writes the app log file (the Tauri shell installs it; Electron routes through `console`).
    pub fn log_sink(&self) -> Arc<dyn LogSink> {
        Arc::new(FileLogSink { backend: self.backend.clone() })
    }
}

struct FileLogSink {
    backend: Backend,
}

impl LogSink for FileLogSink {
    fn log(&self, level: &str, target: &str, message: &str) {
        self.backend.app().log_write_now(level, &format!("[{target}] {message}"));
    }
}
