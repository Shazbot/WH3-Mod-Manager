//! The campaign map's data load on Rust (S3e part 1): startpos and map asset discovery and selection ([`loader`]),
//! the map payload ([`data`], [`geometry`]) and the DDS to PNG conversion ([`dds`]). See `docs/NATIVE.md` ("S3e part 1").
pub mod data;
pub mod decorate;
pub mod cache;
pub mod dds;
pub mod geometry;
pub mod loader;
pub use whmm_core::sha256;

#[cfg(any(test, feature = "test-support"))]
pub mod test_world;

#[cfg(test)]
mod tests;
