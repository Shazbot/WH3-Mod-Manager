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
#[cfg(test)]
mod execute_tests;
#[cfg(test)]
mod tests;

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::packs::{base64, game_of, view_schema};
use crate::registry::Command;

pub use execute::*;
use ids::*;
use localization::*;
use output::*;
use rewrite::*;
use source::*;

#[specta::specta]
pub async fn db_clone_group_output(
    ctx: CommandContext,
    args: DbCloneGroupOutputArgs,
) -> Result<Vec<DbCloneOutputGroup>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || group_output(&args.batches))
        .await?
}

#[specta::specta]
pub async fn db_clone_allocate_ids(
    ctx: CommandContext,
    args: DbCloneAllocateIdsArgs,
) -> Result<Vec<DbCloneAllocatedId>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || allocate_db_clone_ids(args))
        .await?
}

#[specta::specta]
pub async fn db_clone_localization_keys(
    ctx: CommandContext,
    args: DbCloneLocalizationKeysArgs,
) -> Result<Vec<DbCloneLocalizationKey>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || plan_db_clone_localization(args))
        .await?
}

#[specta::specta]
pub async fn db_clone_localization_texts(
    ctx: CommandContext,
    args: DbCloneLocalizationTextsArgs,
) -> Result<DbCloneLocalizationTexts, CommandError> {
    let game = game_of(&args.sources.game)?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let texts = lookup_db_clone_localization(
                &backend.shared,
                game,
                &args.sources,
                args.keys.iter().map(|key| key.0.as_slice()),
            )?;
            Ok(DbCloneLocalizationTexts { texts })
        })
        .await?
}

#[specta::specta]
pub async fn db_clone_encode_cells(ctx: CommandContext, args: DbCloneEncodeCellsArgs) -> Result<Vec<String>, CommandError> {
    ctx.backend().spawn_cpu(move || args.cells.into_iter().map(|cell| encode_cell(cell).map(|bytes| base64(&bytes))).collect()).await?
}

fn wire_localization(encoded: EncodedLocalization) -> DbCloneEncodedLocalization {
    DbCloneEncodedLocalization { bytes_base64: base64(&encoded.bytes), row_cell_offsets: encoded.row_cell_offsets }
}

#[specta::specta]
pub async fn db_clone_encode_localization(
    ctx: CommandContext,
    args: DbCloneEncodeLocalizationArgs,
) -> Result<DbCloneEncodedLocalization, CommandError> {
    ctx.backend()
        .spawn_cpu(move || encode_db_clone_localization(args.rows, args.include_cell_offsets).map(wire_localization))
        .await?
}

#[specta::specta]
pub async fn db_clone_build_localization(
    ctx: CommandContext,
    args: DbCloneBuildLocalizationArgs,
) -> Result<DbCloneBuiltLocalization, CommandError> {
    let game = game_of(&args.sources.game)?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let built = build_localization(&backend.shared, game, args.files, &args.sources, args.include_preview_rows)?;
            Ok(DbCloneBuiltLocalization {
                encoded: built.encoded.map(wire_localization),
                preview_rows: built.preview_rows,
            })
        })
        .await?
}

#[specta::specta]
pub async fn db_clone_rewrite_rows(ctx: CommandContext, args: DbCloneRewriteRowsArgs) -> Result<Vec<Vec<DbCloneRowRewrite>>, CommandError> {
    ctx.backend().spawn_cpu(move || rewrite_rows(args)).await?
}

/// Reads every selected source row in pack and physical-file order, keeping original encoded cell bytes.
#[specta::specta]
pub async fn db_clone_source_rows(ctx: CommandContext, args: DbCloneSourceRowsArgs) -> Result<Vec<DbCloneSourceFile>, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend.clone().spawn_cpu(move || {
        let selection: Vec<(&str, &[u16])> = args.selection.iter().map(|selected| (selected.column_name.as_str(), selected.value.0.as_slice())).collect();
        let files = source_rows(&backend.shared, game, &args.pack_paths, &args.schema_path, &args.table_name, &selection)?;
        let schema = view_schema(&args.schema_path)?;
        Ok(files.into_iter().map(|file| DbCloneSourceFile {
            file_name: file.file_name,
            version: file.version,
            table_schema: schema.tables[&args.table_name][file.version_index].json().to_string(),
            rows: file.rows.into_iter().map(|row| row.into_iter().map(|cell| DbCloneSourceCell {
                column_name: cell.column_name,
                value: cell.value,
                bytes_base64: base64(&cell.bytes),
            }).collect()).collect(),
        }).collect())
    }).await?
}

/// Reads unique GUI-resolved values from one column in pack and row encounter order.
#[specta::specta]
pub async fn db_clone_column_values(ctx: CommandContext, args: DbCloneColumnValuesArgs) -> Result<DbCloneColumnValues, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend.clone().spawn_cpu(move || {
        Ok(DbCloneColumnValues { values: column_values(&backend.shared, game, &args.pack_paths, &args.schema_path, &args.table_name, &args.column_name)? })
    }).await?
}

/// Reads full partial-table rows and forward matches in sorted pack order, reusing pack-view tables and bounded
/// single-column row indexes. A successful key search is confined to the first file containing a match.
#[specta::specta]
pub async fn db_clone_forward_rows(ctx: CommandContext, args: DbCloneForwardRowsArgs) -> Result<Option<DbCloneForwardRows>, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend.clone().spawn_cpu(move || forward_rows(&backend.shared, game, &args)).await?
}

/// Finds reverse references in ordered packs using the same partial GUI parse and resolved cell values as pack view.
/// Parsed table files and reverse-column row indexes are cached by source stamp and schema revision.
#[specta::specta]
pub async fn db_clone_reverse_refs(ctx: CommandContext, args: DbCloneReverseRefsArgs) -> Result<Vec<DbCloneReverseRef>, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend.clone().spawn_cpu(move || {
        reverse_refs(&backend.shared, game, &args.pack_paths, &args.schema_path, &args.table_name, &args.reverse_ref_column, &args.target_columns, &args.value.0)
    }).await?
}

/// Writes generated clone output without changing staged viewer edits. Append retains the source pack bytes and
/// chooses an unused name for every incoming entry.
#[specta::specta]
pub async fn db_clone_write(ctx: CommandContext, args: DbCloneWriteArgs) -> Result<(), CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend.clone().spawn_cpu(move || {
        let db_payloads = args.db_files.into_iter().map(DbCloneDbFile::into_payload);
        let raw_payloads = args.files.into_iter().map(|file| {
            let bytes = whmm_core::db::base64_decode(&file.bytes_base64)
                .map_err(|error| CommandError::invalid_args(error.to_string()))?;
            Ok((file.name, bytes))
        });
        write_output(&backend.shared, game, &args.path, args.append, db_payloads.chain(raw_payloads))
    }).await?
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
    backend.clone().spawn_cpu(move || execute_db_clone(&backend.shared, &args, &ContextReporter { ctx })).await?
}

pub fn commands() -> Vec<Command> {
    collect_commands![db_clone_execute, db_clone_forward_rows, db_clone_source_rows, db_clone_column_values, db_clone_allocate_ids, db_clone_localization_keys, db_clone_localization_texts, db_clone_build_localization, db_clone_reverse_refs, db_clone_encode_cells, db_clone_encode_localization, db_clone_rewrite_rows, db_clone_group_output, db_clone_write]
}
