//! What every operation is given: the filesystem policy, cancellation and progress.
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use whmm_platform::file_identity::{self, RawStat};
use whmm_core::pack::{PackGame, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};

use crate::app_client::AppHost;
use crate::cache::MemoryCache;
use crate::error::{fs_error, AutomationError, Code, Result};
use crate::policy::FilesystemPolicy;
use crate::references::disk::DiskReferences;

/// Cancellation shared with whoever can cancel: a signal handler, or an MCP client.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(AutomationError::cancelled())
        } else {
            Ok(())
        }
    }
}

/// `AutomationProgress`.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub stage: String,
    pub state: Option<&'static str>,
    pub completed: Option<u64>,
    pub total: Option<u64>,
    pub units: Option<u64>,
    pub paths: Option<u64>,
    pub edges: Option<u64>,
    pub message: Option<String>,
}

pub type ProgressSink = Box<dyn Fn(&Progress) + Send + Sync>;

/// What of the cache an operation may use. Byte-sensitive operations read the packs themselves.
pub const CACHE_INDEXES: u8 = 1;
/// Decoded tables, references and model metadata.
pub const CACHE_CONTENT: u8 = 2;

pub struct Context {
    pub policy: FilesystemPolicy,
    pub cancel: CancelToken,
    pub progress: Option<ProgressSink>,
    /// The cache service of the Node tools: pack reads are pinned to the identity of the file at its first read.
    pub use_cache: bool,
    pub max_payload_bytes: u64,
    pub pack_game: PackGame,
    /// The process environment, as discovery reads it (tests replace it).
    pub environment: HashMap<String, String>,
    /// How the running app is reached. Only the program sets it ([`AppHost::current`]): without it the app
    /// operations fail, so that nothing else (a test) reaches the user's app by accident.
    pub app: Option<AppHost>,
    /// The memory cache, shared with the other requests of the process.
    cache: Option<Arc<MemoryCache>>,
    /// Set by `execute` for the operation of this request.
    pub cache_scope: AtomicU8,
    /// Files that are checked once, before the request succeeds, instead of at each use: those of which something
    /// came from the cache, and those a scan over every asset read.
    sources: Mutex<HashMap<String, RawStat>>,
    /// The reference files on disk; used with the memory cache.
    pub disk: DiskReferences,
}

impl Context {
    pub fn new(policy: FilesystemPolicy) -> Self {
        let cancel = policy.cancel_token();
        Self {
            policy,
            cancel,
            progress: None,
            use_cache: false,
            max_payload_bytes: DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
            pack_game: PackGame::Wh3,
            environment: std::env::vars_os()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.to_string_lossy().into_owned(),
                    )
                })
                .collect(),
            app: None,
            cache: None,
            cache_scope: AtomicU8::new(CACHE_INDEXES | CACHE_CONTENT),
            sources: Mutex::default(),
            disk: DiskReferences::default(),
        }
    }

    pub fn set_cache(&mut self, cache: Arc<MemoryCache>) {
        self.use_cache = true;
        self.cache = Some(cache);
    }

    /// The cache, when this request's operation may use that part of it.
    pub fn cache(&self, part: u8) -> Option<&MemoryCache> {
        self.cache
            .as_deref()
            .filter(|_| self.cache_scope.load(Ordering::Relaxed) & part != 0)
    }

    fn sources(&self) -> MutexGuard<'_, HashMap<String, RawStat>> {
        self.sources
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Has the file checked against the identity it was opened with when the request ends.
    pub(crate) fn check_later(&self, path: &str, stat: &RawStat) {
        let mut sources = self.sources();
        if !sources.contains_key(path) {
            sources.insert(path.to_string(), *stat);
        }
    }

    /// Forgets what an earlier request left.
    pub(crate) fn forget_sources(&self) {
        self.sources().clear();
    }

    /// Fails when a file given to [`Context::check_later`] is no longer the same. Asked before an output is published
    /// and when the request ends.
    pub fn check_sources(&self) -> Result<()> {
        let sources = self.sources().clone();
        for (path, stat) in sources {
            let current =
                file_identity::stat(Path::new(&path)).map_err(|e| fs_error(&e, "stat", &path))?;
            if current != stat {
                return Err(AutomationError::with(
                    Code::Conflict,
                    "Pack changed since its index was read",
                    crate::object!("packPath" => &path),
                ));
            }
        }
        Ok(())
    }

    /// An environment variable (names are case-insensitive on Windows).
    pub fn env(&self, name: &str) -> Option<&str> {
        match self.environment.get(name) {
            Some(value) => Some(value),
            None if cfg!(windows) => self
                .environment
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str()),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_that_changes_before_the_end_fails_the_request() {
        let file = std::env::temp_dir().join(format!("whmm-cache-hit-{}", std::process::id()));
        let path = file.to_string_lossy().into_owned();
        std::fs::write(&file, b"one").unwrap();
        let context = Context::new(FilesystemPolicy::new(None, None, CancelToken::default()));
        context.check_later(&path, &file_identity::stat(&file).unwrap());
        assert!(context.check_sources().is_ok());
        context.check_later(&path, &file_identity::stat(&file).unwrap());
        std::fs::write(&file, b"other").unwrap();
        let error = context.check_sources().unwrap_err();
        assert_eq!(error.code, Code::Conflict);
        std::fs::remove_file(&file).unwrap();
    }
}
