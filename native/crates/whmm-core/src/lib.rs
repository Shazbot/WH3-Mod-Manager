//! Pure Rust core for WHMM. No shell dependency so it stays unit-testable on its own.
#![deny(unsafe_code)] // exceptions are the SHA extensions in `sha256`, `host_env` and `safe_delete`

pub mod codec_bench;
pub mod collation;
pub mod compression;
pub mod db;
pub mod fs_safe;
pub mod js;
pub mod json;
pub mod lua_check;
pub mod pack;
pub mod pack_write;
pub mod physical_path;
pub mod rmv2;
#[cfg(target_os = "linux")]
#[allow(unsafe_code)] // `openat`, `unlinkat` and friends
pub mod safe_delete;
pub mod search_text;
pub mod sha1;
pub mod sha256;
pub mod table_problem;
pub mod vanilla_db_cache;
pub mod vanilla_loc_cache;
pub mod vanilla_pack_files_cache;
pub mod vanilla_pack_index;
pub mod game_paths;
pub mod host_env;
pub mod xml_check;
pub mod zstd_codec;
