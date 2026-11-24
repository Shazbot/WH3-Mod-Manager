//! Mod compatibility check engine (S1b-1, S1b-2): pack loading plus every check, including DB table reference resolution.
//! Pure Rust; the backend wraps [`run`] as the `compat_check` command. See `docs/NATIVE.md` ("Compat check engine").
#![forbid(unsafe_code)]

pub mod analysis;
pub mod checks;
pub mod collation;
pub mod engine;
pub mod js;
pub mod keys;
pub mod load;
pub mod model;
pub mod paths;
pub mod refs;
pub mod result;

pub use checks::Report;
pub use engine::{run, CompatError, CompatInput};
pub use result::{CheckType, PackCollisions};
