//! The headless operations behind `whmm-cli` and the MCP server: request schemas, the response envelope, the
//! filesystem policy, pack access and the operations. A port of `src/automation`; the Node code is the reference and
//! `scripts/headless-parity.mjs` compares the two.
#![deny(unsafe_code)]

pub mod app_client;
pub mod cache;
pub mod context;
pub mod discovery;
pub mod error;
pub mod glob;
pub mod ops;
pub mod pack_access;
pub mod pack_names;
pub mod policy;
pub mod references;
pub mod registry;
pub mod requests;
pub mod schema;
pub mod tables;
pub mod tsv;
pub mod value;

pub use context::{CancelToken, Context, Progress};
pub use error::{AutomationError, Code, Result};
pub use value::Value;
pub use whmm_core::json::{Json, JsonObject};
