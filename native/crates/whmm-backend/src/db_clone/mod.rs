//! DB Clone backend (S4d): plain functions that the commands wrap, and the schema reference graph.
//!
//! Each submodule holds plain synchronous functions that take `&Shared` or borrowed inputs and return Rust values
//! (cell bytes as `Vec<u8>`, no JSON, no base64, no `spawn_cpu`). The `#[specta::specta]` commands in this file only
//! run them on the CPU pool and shape the wire form.
mod coerce;
mod execute;
mod ids;
mod localization;
mod output;
pub(crate) mod refs;
mod rewrite;
mod routing;
pub(crate) mod source;
mod tree;
#[cfg(test)]
mod execute_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tree_tests;

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

pub use execute::*;
pub use tree::*;

/// Builds the reference tree of a DB Clone (`buildDBReferenceTree`) as a flat pre-order list, or null where the
/// TypeScript returns undefined. `buildDBReferenceTree` in `src/DBClone.ts` is an adapter over it.
#[specta::specta]
pub async fn db_clone_tree(ctx: CommandContext, args: DbCloneTreeArgs) -> Result<Option<Vec<DbCloneTreeWireNode>>, CommandError> {
    let backend = ctx.backend().clone();
    backend.clone().spawn_heavy(move || build_tree(&backend.shared, &args)).await?
}

/// Finds the indirect references of one node (`buildDBIndirectReferences`), in order, as parentless nodes.
#[specta::specta]
pub async fn db_clone_indirect_refs(ctx: CommandContext, args: DbCloneIndirectRefsArgs) -> Result<Vec<DbCloneTreeWireNode>, CommandError> {
    let backend = ctx.backend().clone();
    backend.clone().spawn_heavy(move || build_indirect_refs(&backend.shared, &args)).await?
}

/// Reports the non-terminal progress of a run as `db_clone_progress` events and reads the request's cancellation.
struct ContextReporter {
    ctx: CommandContext,
}

impl Reporter for ContextReporter {
    fn progress(&self, stage: &'static str, message: Option<&str>, current: Option<usize>, total: Option<usize>) {
        self.ctx.emit(&DbCloneProgress {
            request_id: self.ctx.request_id().map(str::to_string),
            stage: stage.to_string(),
            message: message.map(str::to_string),
            current,
            total,
        });
    }

    fn cancelled(&self) -> bool {
        self.ctx.is_cancelled()
    }
}

/// Runs a whole DB Clone (`executeDBDuplication`): validation, indirect discovery, row rewriting, localisation and the
/// write or the generated rows. Events: `db_clone_progress` (non-terminal stages only). A failure the clone dialog
/// reports is a result with `status: "error"`; unexpected failures are command errors. See `execute.rs`.
#[specta::specta]
pub async fn db_clone_execute(ctx: CommandContext, args: DbCloneExecuteArgs) -> Result<DbCloneExecuteResult, CommandError> {
    let backend = ctx.backend().clone();
    backend.clone().spawn_heavy(move || execute_db_clone(&backend.shared, &args, &ContextReporter { ctx })).await?
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![db_clone_execute, db_clone_indirect_refs, db_clone_tree]
}
