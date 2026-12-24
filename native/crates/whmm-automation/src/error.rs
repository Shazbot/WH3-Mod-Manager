//! `errors.ts`: error codes, exit codes, the response envelope, and Node's file system error texts.
use std::io;

use crate::value::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    InvalidArgument,
    IoAccess,
    Unsupported,
    Validation,
    Conflict,
    Cancelled,
    Internal,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::InvalidArgument => "INVALID_ARGUMENT",
            Code::IoAccess => "IO_ACCESS",
            Code::Unsupported => "UNSUPPORTED",
            Code::Validation => "VALIDATION",
            Code::Conflict => "CONFLICT",
            Code::Cancelled => "CANCELLED",
            Code::Internal => "INTERNAL",
        }
    }

    pub fn exit_code(self) -> i32 {
        match self {
            Code::InvalidArgument => 2,
            Code::IoAccess => 3,
            Code::Unsupported => 4,
            Code::Validation | Code::Conflict => 5,
            Code::Cancelled => 130,
            Code::Internal => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AutomationError {
    pub code: Code,
    pub message: String,
    pub details: Option<Box<Value>>,
}

pub type Result<T> = std::result::Result<T, AutomationError>;

impl AutomationError {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
        }
    }
    pub fn with(code: Code, message: impl Into<String>, details: Value) -> Self {
        Self {
            code,
            message: message.into(),
            details: Some(Box::new(details)),
        }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(Code::InvalidArgument, message)
    }
    pub fn cancelled() -> Self {
        Self::new(Code::Cancelled, "Operation was cancelled")
    }

    /// `{ ok: false, error }`.
    pub fn to_response(&self) -> Value {
        let mut error = crate::object!("code" => self.code.as_str(), "message" => &self.message);
        if let Some(details) = &self.details {
            error.set("details", (**details).clone());
        }
        crate::object!("ok" => false, "error" => error)
    }
}

impl std::fmt::Display for AutomationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for AutomationError {}

/// The `code` Node reports for an I/O error, with libuv's text.
fn node_code(error: &io::Error) -> Option<(&'static str, &'static str)> {
    use io::ErrorKind as Kind;
    if let Some(found) = error.raw_os_error().and_then(raw_code) {
        return Some(found);
    }
    Some(match error.kind() {
        Kind::NotFound => ("ENOENT", "no such file or directory"),
        Kind::NotADirectory => ("ENOTDIR", "not a directory"),
        Kind::PermissionDenied => ("EACCES", "permission denied"),
        Kind::AlreadyExists => ("EEXIST", "file already exists"),
        Kind::IsADirectory => ("EISDIR", "illegal operation on a directory"),
        Kind::ReadOnlyFilesystem => ("EROFS", "read-only file system"),
        Kind::StorageFull => ("ENOSPC", "no space left on device"),
        Kind::DirectoryNotEmpty => ("ENOTEMPTY", "directory not empty"),
        Kind::InvalidFilename => ("ENAMETOOLONG", "name too long"),
        Kind::ResourceBusy => ("EBUSY", "resource busy or locked"),
        _ => return None,
    })
}

/// The system errors `io::ErrorKind` cannot tell apart, or names differently from libuv.
#[cfg(windows)]
fn raw_code(raw: i32) -> Option<(&'static str, &'static str)> {
    Some(match raw {
        // ERROR_ACCESS_DENIED and ERROR_PRIVILEGE_NOT_HELD.
        5 | 1314 => ("EPERM", "operation not permitted"),
        // ERROR_NOACCESS, ERROR_ELEVATION_REQUIRED and ERROR_CANT_ACCESS_FILE.
        998 | 740 | 1920 => ("EACCES", "permission denied"),
        // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION.
        32 | 33 => ("EBUSY", "resource busy or locked"),
        // ERROR_DIRECTORY.
        267 => ("ENOTDIR", "not a directory"),
        _ => return None,
    })
}

#[cfg(not(windows))]
fn raw_code(raw: i32) -> Option<(&'static str, &'static str)> {
    // EPERM; `io::ErrorKind` folds it into EACCES.
    (raw == 1).then_some(("EPERM", "operation not permitted"))
}

/// A Node file system error: `ENOENT: no such file or directory, open '<path>'`, mapped like
/// `automationErrorFromUnknown`. `path` is the text after the system call, quotes included.
fn fs_error_text(error: &io::Error, syscall: &str, paths: &str) -> AutomationError {
    let Some((code, text)) = node_code(error) else {
        return AutomationError::new(Code::Internal, error.to_string());
    };
    let mapped = match code {
        "EEXIST" => Code::Conflict,
        "ENOENT" | "EACCES" | "EPERM" | "EROFS" | "ENOTDIR" => Code::IoAccess,
        _ => Code::Internal,
    };
    AutomationError::new(mapped, format!("{code}: {text}, {syscall} {paths}"))
}

pub fn fs_error(error: &io::Error, syscall: &str, path: &str) -> AutomationError {
    fs_error_text(error, syscall, &format!("'{path}'"))
}

/// The two-path form (`link 'a' -> 'b'`).
pub fn fs_error2(error: &io::Error, syscall: &str, from: &str, to: &str) -> AutomationError {
    fs_error_text(error, syscall, &format!("'{from}' -> '{to}'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(raw: i32) -> (Code, String) {
        let error = fs_error(&io::Error::from_raw_os_error(raw), "open", "x");
        (error.code, error.message)
    }

    #[test]
    #[cfg(windows)]
    fn permission_errors_have_libuv_codes() {
        let denied = "EPERM: operation not permitted, open 'x'".to_string();
        assert_eq!(message(5), (Code::IoAccess, denied));
        let locked = "EBUSY: resource busy or locked, open 'x'".to_string();
        assert_eq!(message(32), (Code::Internal, locked));
    }

    #[test]
    #[cfg(unix)]
    fn permission_errors_have_libuv_codes() {
        let denied = "EPERM: operation not permitted, open 'x'".to_string();
        assert_eq!(message(1), (Code::IoAccess, denied));
        let access = "EACCES: permission denied, open 'x'".to_string();
        assert_eq!(message(13), (Code::IoAccess, access));
    }
}
