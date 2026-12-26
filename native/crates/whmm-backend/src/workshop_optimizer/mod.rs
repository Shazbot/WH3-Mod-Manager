//! The Workshop optimizer's cache core and command orchestration.
//! The TypeScript originals (`src/workshopModOptimizer/{cacheKey,cache,packInspection,hostRunner}.ts`) stay in
//! `test/helpers/legacyOptimizer/`, and the S20-0 goldens in `test/fixtures/workshopOptimizer/` are the contract.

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
#[cfg(all(test, unix))]
mod proton_real_tests;

pub(crate) use whmm_core::js::js_trim;

#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<crate::registry::Command> {
    let mut commands = optimizer::commands();
    commands.extend(background::commands());
    commands
}
