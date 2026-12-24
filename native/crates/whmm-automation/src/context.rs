//! What every operation is given: the filesystem policy, cancellation and progress.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use whmm_core::pack::DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES;

use crate::error::{AutomationError, Result};
use crate::policy::FilesystemPolicy;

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

pub struct Context {
    pub policy: FilesystemPolicy,
    pub cancel: CancelToken,
    pub progress: Option<ProgressSink>,
    /// The cache service of the Node tools: pack reads are pinned to the identity of the file at its first read.
    pub use_cache: bool,
    pub max_payload_bytes: u64,
    /// The process environment, as discovery reads it (tests replace it).
    pub environment: HashMap<String, String>,
    pub pack_index_misses: AtomicU64,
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
            environment: std::env::vars_os()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.to_string_lossy().into_owned(),
                    )
                })
                .collect(),
            pack_index_misses: AtomicU64::new(0),
        }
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
