//! DB/LOC table codec and WH3 schema loading. Port of `src/packCore/dbCodec.ts`,
//! `loadPackedTable` version selection (`src/automation/tables.ts`) and `src/schema.ts`.
//!
//! Every error message equals the TypeScript one. No production caller uses this yet.
pub mod cell_view;
mod codec;
mod json;
mod lenient;
mod schema;

pub use codec::*;
pub use json::*;
pub use lenient::*;
pub use schema::*;

/// Error carrying the exact TypeScript message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbError(pub String);

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DbError {}

pub(crate) fn err<T>(message: impl Into<String>) -> Result<T, DbError> {
    Err(DbError(message.into()))
}
#[cfg(test)]
mod tests;
