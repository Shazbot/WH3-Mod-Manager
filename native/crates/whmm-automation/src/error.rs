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
    #[cfg(windows)]
    if error.raw_os_error() == Some(267) {
        return Some(("ENOTDIR", "not a directory"));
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
