//! Native patches: the manifest/template/schema code shared by the flow node and the launch planner (S8).
//! Pure Rust, no napi.
#![forbid(unsafe_code)]

pub mod hashing;
pub mod jsonparse;
pub mod manifest;
pub mod schema;
pub mod semver;
pub mod template;
