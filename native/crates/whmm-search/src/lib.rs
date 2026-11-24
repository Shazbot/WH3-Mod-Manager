//! The global search engine (S2a): `runGlobalSearch` and its DB, loc and file sources in Rust, matching over UTF-16 code
//! units like JavaScript. The backend wraps [`run`] as the `global_search` command. See `docs/NATIVE.md`
//! ("Global search engine (S2a)").
#![forbid(unsafe_code)]

pub mod engine;
pub mod matcher;
pub mod model;
pub mod pack;
pub mod scan;
pub mod state;
pub mod tables;
pub mod units;
pub mod vanilla;

pub use engine::run;
pub use model::*;
