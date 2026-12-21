//! The Workshop optimizer's cache core and command orchestration.
//! The TypeScript originals (`src/workshopModOptimizer/{cacheKey,cache,packInspection,hostRunner}.ts`) stay in
//! `test/helpers/legacyOptimizer/`, and the S20-0 goldens in `test/fixtures/workshopOptimizer/` are the contract.
#![allow(dead_code)]

pub mod background;
pub(crate) mod cache;
pub mod host_lines;
pub(crate) mod inspect;
pub(crate) mod key;
pub mod optimizer;
pub mod visual_check;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod real_data_tests;

/// `String#trim`: the JavaScript `\s` set (white space and line terminators) on both ends.
pub(crate) fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| (c as u32) <= 0xFFFF && whmm_core::js::is_js_whitespace(c as u16))
}

pub(crate) fn commands() -> Vec<crate::registry::Command> {
    let mut commands = optimizer::commands();
    commands.extend(background::commands());
    commands.extend(visual_check::commands());
    commands
}
