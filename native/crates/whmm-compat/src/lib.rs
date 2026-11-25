//! Mod compatibility check engine (S1b-1, S1b-2): pack loading plus every check, including DB table reference resolution.
//! Pure Rust; the backend wraps [`run`] as the `compat_check` command. See `docs/NATIVE.md` ("Compat check engine").
#![forbid(unsafe_code)]

pub mod analysis;
pub mod analysis_cache;
pub mod checks;
pub mod engine;
pub mod keys;
pub mod load;
pub mod model;
pub mod paths;
pub mod refs;
pub mod result;

pub use whmm_core::{collation, js};

pub use checks::Report;
pub use engine::{run, run_with_stats, CompatError, CompatInput, RunStats};
pub use result::{CheckType, PackCollisions};
