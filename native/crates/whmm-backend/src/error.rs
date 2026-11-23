use serde::{Deserialize, Serialize};

pub const UNKNOWN_COMMAND: &str = "UNKNOWN_COMMAND";
pub const INVALID_ARGS: &str = "INVALID_ARGS";
pub const CANCELLED: &str = "CANCELLED";
pub const INTERNAL: &str = "INTERNAL";
/// A vanilla cache file that is foreign, old, truncated or stale (read commands only; `*_open` reports a miss as a result).
pub const CACHE_MISS: &str = "CACHE_MISS";
/// A vanilla DB cache block failed its checksum.
pub const CACHE_INTEGRITY: &str = "CACHE_INTEGRITY";
/// A vanilla DB cache block passed its checksum but does not decode (row count drift, non-finite numbers...).
pub const CACHE_INVALID: &str = "CACHE_INVALID";

/// Error of every backend command. Crosses the wire as JSON `{ "code": "...", "message": "..." }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CommandError {
    pub code: String,
    pub message: String,
}

impl CommandError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }
    pub fn unknown_command(name: &str) -> Self {
        Self::new(UNKNOWN_COMMAND, format!("Unknown backend command: {name}"))
    }
    pub fn invalid_args(message: impl Into<String>) -> Self {
        Self::new(INVALID_ARGS, message)
    }
    pub fn cancelled() -> Self {
        Self::new(CANCELLED, "Cancelled")
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(INTERNAL, message)
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| format!("{{\"code\":\"{INTERNAL}\",\"message\":\"unserialisable error\"}}"))
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for CommandError {}
