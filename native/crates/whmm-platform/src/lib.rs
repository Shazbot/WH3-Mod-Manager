//! What the headless tools share with the app, apart from the backend so that building them does not build it: file
//! identity, the config and game tables, Steam's install roots and the endpoint of the control pipe.
//! `whmm-backend` re-exports all of it.
pub mod config;
pub mod endpoint;
pub mod file_identity;
pub mod games;
pub mod steam;

/// Name of the file that tells the CLI where to find the app (`APP_CONTROL_INFO_FILE_NAME` in `protocol.ts`).
pub const INFO_FILE_NAME: &str = "app-control.json";
/// Version of the control pipe's line protocol.
pub const PROTOCOL_VERSION: u32 = 1;
