//! The Workshop optimizer's pure core (S20-1a): cache keys, the persistent cache, pack inspection and the host's line
//! protocol. No commands and no wiring yet; S20-1b adds the optimizer run, the visual check and the commands on top.
//! The TypeScript originals (`src/workshopModOptimizer/{cacheKey,cache,packInspection,hostRunner}.ts`) stay in
//! `test/helpers/legacyOptimizer/`, and the S20-0 goldens in `test/fixtures/workshopOptimizer/` are the contract.
#![allow(dead_code)] // until S20-1b uses it

pub(crate) mod cache;
pub(crate) mod host_lines;
pub(crate) mod inspect;
pub(crate) mod key;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod real_data_tests;

/// `String#trim`: the JavaScript `\s` set (white space and line terminators) on both ends.
pub(crate) fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| (c as u32) <= 0xFFFF && whmm_core::js::is_js_whitespace(c as u16))
}
