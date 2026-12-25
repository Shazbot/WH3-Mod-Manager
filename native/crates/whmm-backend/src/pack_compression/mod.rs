//! PFH5 analysis and lossless compression transactions (S21-1a).
mod analyze;
pub(crate) mod cache;
mod guardrail;
pub(crate) mod policy;
mod transaction;

pub(crate) use transaction::compress_for_staging_with_progress as compress_for_staging_with_progress_internal;

pub(crate) use analyze::pack_compression_analyze;
pub(crate) use transaction::pack_compression_compress;

#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<crate::registry::Command> {
    crate::collect_commands![pack_compression_analyze, pack_compression_compress]
}

#[cfg(test)]
mod tests;
