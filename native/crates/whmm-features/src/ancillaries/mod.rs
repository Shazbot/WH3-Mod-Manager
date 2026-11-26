//! Ancillaries tab data (S3d-1): the eight tables and the loc keys they read ([`extract`]), the merged rows and the
//! built data ([`assemble`]), pending rows and their validation ([`pending`]), the catalog and detail answers
//! ([`view`]) and the two disk caches ([`cache`]: the vanilla core, [`model_cache`]: the finished model).
pub mod assemble;
pub mod cache;
pub mod extract;
pub mod model_cache;
pub mod pending;
pub mod view;

#[cfg(test)]
mod tests;

use whmm_core::js::is_js_whitespace;

pub use crate::unit_viewer::Num;

/// `String#trim`.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| (c as u32) <= 0xffff && is_js_whitespace(c as u16))
}
