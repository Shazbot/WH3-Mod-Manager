//! Shared by the two ESF commands (S22-1): the request's cancel token as a `whmm-esf` check, the error mapping and the
//! Node-compatible read error.
use std::sync::Arc;

use whmm_esf::cancel::CancelCheck;
use whmm_esf::EsfError;

use crate::backend::CommandContext;
use crate::error::CommandError;

/// The check `whmm-esf` polls: true once the request is cancelled.
pub(crate) fn cancel_check(ctx: &CommandContext) -> CancelCheck {
    let token = ctx.cancel_token();
    Arc::new(move || token.is_cancelled())
}

/// A cancelled run is `CANCELLED`; every other codec error keeps its TypeScript text as an `INTERNAL` message.
pub(crate) fn esf_error(error: EsfError) -> CommandError {
    if error.is_cancelled() {
        CommandError::cancelled()
    } else {
        CommandError::internal(error.0)
    }
}

/// The message Node's `readFile` throws for a missing or unreadable file.
pub(crate) fn node_read_error(path: &str, error: &std::io::Error) -> CommandError {
    let message = match error.kind() {
        std::io::ErrorKind::NotFound => format!("ENOENT: no such file or directory, open '{path}'"),
        std::io::ErrorKind::PermissionDenied => format!("EACCES: permission denied, open '{path}'"),
        _ => format!("Failed to read {path}: {error}"),
    };
    CommandError::internal(message)
}

pub(crate) fn node_write_error(path: &str, error: &std::io::Error) -> CommandError {
    CommandError::internal(format!("Failed to write {path}: {error}"))
}
