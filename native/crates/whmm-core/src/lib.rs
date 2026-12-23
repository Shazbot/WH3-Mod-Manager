//! Pure Rust core for WHMM. No Node/napi dependency so it stays unit-testable on its own.
#![deny(unsafe_code)] // the SHA extensions module in `sha256` is the one allowed exception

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
pub mod search_text;
pub mod sha1;
pub mod sha256;
pub mod vanilla_db_cache;
pub mod vanilla_loc_cache;
pub mod vanilla_pack_files_cache;
pub mod vanilla_pack_index;
pub mod game_paths;
pub mod host_env;
pub mod xml_check;
pub mod zstd_codec;

/// Crate version, reported by the Node addon as `nativeVersion()`.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_semver_like() {
        let v = version();
        assert!(!v.is_empty());
        assert_eq!(v.split('.').count(), 3);
    }
}
