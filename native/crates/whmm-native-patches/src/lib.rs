//! Native patches: the manifest/template/schema code shared by the flow node and the launch planner (S8).
//! Pure Rust, no napi.
#![forbid(unsafe_code)]

pub mod decode;
pub mod discovery;
pub mod failure;
pub mod assets;
pub mod compose;
pub mod contribution;
pub mod flow_merge;
pub mod helper;
pub mod hashing;
pub mod index;
pub(crate) mod jsx;
pub mod jsonparse;
pub mod messages;
pub mod payloads;
pub mod plan;
pub mod manifest;
pub mod schema;
pub mod select;
pub mod semver;
pub mod template;
