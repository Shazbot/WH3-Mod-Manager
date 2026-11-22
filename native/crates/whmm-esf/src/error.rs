use std::fmt;

/// An error whose `Display` text is exactly the message the TypeScript code throws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EsfError(pub String);

impl fmt::Display for EsfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EsfError {}

pub type Result<T> = std::result::Result<T, EsfError>;

/// `return Err(EsfError(format!(..)))`.
#[macro_export]
macro_rules! bail {
    ($($arg:tt)*) => {
        return Err($crate::error::EsfError(format!($($arg)*)))
    };
}

pub fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(EsfError(message.into()))
}
