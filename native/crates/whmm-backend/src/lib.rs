//! Tauri-shaped backend core: a long-lived `Backend`, events, cancellation, a log bridge and specta-generated
//! TypeScript types. The Tauri shell calls the typed methods of `Backend::app()`. The command functions can also be
//! called by name with JSON, through a registry that only tests build (`test-harness` feature).
mod ancillaries;
pub mod app;
mod app_control;
mod asset_editor_ipc;
#[cfg_attr(all(not(windows), not(test)), expect(dead_code, reason = "the serve client is Windows only (named pipe); its codec and session core build everywhere"))]
mod asset_host_frame;
#[cfg_attr(not(windows), expect(dead_code, reason = "the serve client is Windows only (named pipe); its codec and session core build everywhere"))]
mod asset_host_manager;
mod asset_host_proton;
mod asset_host_run;
#[cfg_attr(not(windows), expect(dead_code, reason = "the serve client is Windows only (named pipe); its codec and session core build everywhere"))]
mod asset_host_serve;
#[cfg_attr(not(windows), expect(dead_code, reason = "the serve client is Windows only (named pipe); its codec and session core build everywhere"))]
mod asset_host_serve_run;
mod backend;
pub mod bindings;
mod buildings;
mod campaign_load;
mod campaign_save;
#[cfg(any(test, feature = "test-harness"))]
pub mod commands;
mod compat;
pub mod config_io;
mod customizable_mods;
mod db_clone;
mod error;
mod esf_common;
mod esf_map;
pub mod events;
pub mod file_identity;
mod flows;
mod game_log_list;
pub mod game_logs;
pub mod game_paths;
mod http_lookup;
#[cfg(all(test, unix))]
mod host_env_tests;
mod launch_io;
mod launch_packs;
pub mod log_bridge;
mod mixer_startpos;
mod mod_file_actions;
pub mod mod_files;
pub mod mod_scan;
mod modding_packs;
mod native_patch_handles;
mod native_patch_templates;
mod native_patches;
#[cfg(any(test, feature = "test-harness"))]
mod native_patches_protocol;
mod node_fs_error;
mod pack_compression;
mod pack_headers;
mod pack_import_plan;
mod pack_search;
mod pack_view;
mod packs;
mod registry;
mod rpfm_tsv;
mod schema_cache;
mod search;
mod shell_open;
mod skills;
mod steam_worker;
mod steam_workshop;
mod tech;
mod unit_viewer;
mod vanilla_cache;
mod vanilla_loc_store;
mod vanilla_pack_cache;
mod vanilla_pack_files_store;
mod visuals;
pub(crate) mod visuals_session;
mod watch;
pub mod workshop_optimizer;
mod workshop_staging;

/// What a client of the control pipe shares with the app's server: the endpoint, the protocol version and the name of
/// the file that records the app's path.
pub use app_control::{
    endpoint as control_endpoint, wire::PROTOCOL_VERSION as CONTROL_PROTOCOL_VERSION,
    INFO_FILE_NAME as CONTROL_INFO_FILE_NAME,
};
pub use backend::{set_allocator_collect, Backend, CancelToken, CommandContext};
pub use whmm_core::host_env;
pub use error::{
    CommandError, CACHE_INTEGRITY, CACHE_INVALID, CACHE_MISS, CANCELLED, INTERNAL, INVALID_ARGS,
    UNKNOWN_COMMAND,
};
pub use events::{BackendEvent, EventSink, NullSink, WindowTarget};
pub use log_bridge::LogSink;
#[cfg(any(test, feature = "test-harness"))]
pub use registry::Command;

#[cfg(test)]
mod campaign_save_tests;
#[cfg(test)]
mod esf_removal_golden_tests;
#[cfg(test)]
mod flow_corpus_tests;
#[cfg(test)]
mod flow_parity_tests;
#[cfg(test)]
mod http_lookup_tests;
#[cfg(test)]
mod index_test_support;
#[cfg(test)]
mod index_tests;
#[cfg(test)]
mod mixer_startpos_tests;
#[cfg(test)]
mod native_patch_parity_tests;
#[cfg(test)]
mod golden_support;
#[cfg(test)]
mod compat_golden_tests;
#[cfg(test)]
mod cache_parity_golden_tests;
#[cfg(test)]
mod campaign_save_golden_tests;
#[cfg(test)]
mod db_clone_golden_tests;
#[cfg(test)]
mod global_search_golden_tests;
#[cfg(test)]
mod parity_support;
#[cfg(test)]
mod save_serialisation_tests;
#[cfg(test)]
mod s24_test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod unsupported_tables_tests;
#[cfg(test)]
mod vanilla_db_store_tests;
#[cfg(test)]
mod vanilla_loc_store_tests;
