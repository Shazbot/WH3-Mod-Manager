//! Tauri-shaped backend core: a long-lived `Backend`, a command router with serde in/out, events, cancellation, a
//! log bridge and specta-generated TypeScript bindings. Pure Rust (no napi); `whmm-node` adapts it to Node and a
//! future Tauri shell registers the same `#[specta::specta]` commands directly.
mod ancillaries;
pub mod app;
mod app_control;
mod asset_editor_ipc;
#[cfg_attr(not(windows), allow(dead_code))] // the serve client is Windows only (named pipe); its codec and session core build everywhere
mod asset_host_frame;
#[cfg_attr(not(windows), allow(dead_code))]
mod asset_host_manager;
mod asset_host_run;
#[cfg_attr(not(windows), allow(dead_code))]
mod asset_host_serve;
#[cfg_attr(not(windows), allow(dead_code))]
mod asset_host_serve_run;
mod buildings;
mod backend;
pub mod bindings;
pub mod commands;
mod compat;
pub mod config_io;
mod db_clone;
mod error;
mod esf_common;
mod esf_map;
mod campaign_save;
mod mixer_startpos;
mod file_identity;
mod flows;
pub mod game_paths;
pub mod game_logs;
mod game_log_list;
mod campaign_load;
mod rpfm_tsv;
mod pack_import_plan;
mod modding_packs;
mod http_lookup;
pub mod events;
pub mod log_bridge;
mod launch_io;
mod launch_packs;
mod node_fs_error;
mod native_patch_handles;
mod native_patch_templates;
mod native_patches;
mod native_patches_protocol;
mod pack_headers;
mod pack_compression;
mod customizable_mods;
pub mod mod_files;
mod mod_file_actions;
pub mod mod_scan;
mod pack_view;
mod packs;
mod registry;
mod schema_cache;
mod search;
mod shell_open;
mod skills;
mod steam_workshop;
mod steam_worker;
mod workshop_optimizer;
mod workshop_staging;
mod tech;
mod unit_viewer;
mod visuals;
mod visuals_session;
mod vanilla_cache;
mod vanilla_loc_store;
mod vanilla_pack_cache;
mod vanilla_pack_files_store;
mod watch;

pub use backend::{Backend, CancelToken, CommandContext};
pub use error::{
    CommandError, CACHE_INTEGRITY, CACHE_INVALID, CACHE_MISS, CANCELLED, INTERNAL, INVALID_ARGS, UNKNOWN_COMMAND,
};
pub use events::{BackendEvent, EventSink, NullSink, WindowTarget};
pub use log_bridge::LogSink;
pub use registry::{Command, CommandSignature};

#[cfg(test)]
mod s24_test_support;
#[cfg(test)]
mod campaign_save_tests;
#[cfg(test)]
mod mixer_startpos_tests;
#[cfg(test)]
mod esf_removal_golden_tests;
#[cfg(test)]
mod index_test_support;
#[cfg(test)]
mod index_tests;
#[cfg(test)]
mod http_lookup_tests;
#[cfg(test)]
mod vanilla_db_store_tests;
#[cfg(test)]
mod vanilla_loc_store_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod unsupported_tables_tests;
