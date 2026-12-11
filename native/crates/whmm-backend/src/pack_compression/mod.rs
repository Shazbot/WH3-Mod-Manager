//! PFH5 analysis and lossless compression transactions (S21-1a).
mod analyze;
pub(crate) mod cache;
mod guardrail;
pub(crate) mod policy;
mod transaction;

use analyze::pack_compression_analyze;
use transaction::pack_compression_compress;

pub(crate) fn commands() -> Vec<crate::registry::Command> {
    crate::collect_commands![pack_compression_analyze, pack_compression_compress]
}

#[cfg(test)]
mod tests;
