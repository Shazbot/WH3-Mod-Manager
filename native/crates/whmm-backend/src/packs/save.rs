//! Writing packs: empty, generated, committed flow and save.

use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{compare_packed_file_names, normalize_pack_file_path_key, PackSaveError};

use crate::backend::{Backend, CommandContext};
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::pack_view::JsTextOwned;
use super::staging::{SavedStaging, report_staging, staged_state};
use super::registry::{Staging, stamp_of};
#[cfg(any(test, feature = "test-harness"))]
use super::base64;
use super::game_of;
use super::view::same_path;

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackSaveArgs {
    pub path: String,
    pub game: String,
    #[serde(default)]
    pub destination: Option<String>,
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackSaveResult {
    pub saved_path: String,
    pub replaced_original: bool,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackWriteCommittedFlowArgs {
    pub path: String,
    pub game: String,
    pub name: String,
    pub text: String,
    #[serde(default)]
    pub overwrite_existing: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackWriteCommittedFlowResult {
    pub saved_path: String,
    pub flow_name: String,
    pub already_exists: bool,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackCreateEmptyArgs {
    pub path: String,
    pub game: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackCreateEmptyResult {
    pub saved_path: String,
}

/// Creates an empty pack without replacing a path another writer created concurrently.
pub async fn pack_create_empty(
    ctx: CommandContext,
    args: PackCreateEmptyArgs,
) -> Result<PackCreateEmptyResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let path = args.path;
            let slot = backend.shared.packs.slot(&path)?;
            let _saving = backend
                .shared
                .packs
                .save_gate
                .lock()
                .map_err(|_| CommandError::internal("pack save gate poisoned"))?;
            let operation = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .operation
                .clone();
            let _operation = operation
                .lock()
                .map_err(|_| CommandError::internal("pack operation poisoned"))?;
            if std::fs::symlink_metadata(&path).is_ok() {
                return Err(writer_error(PackSaveError::TargetExists));
            }
            whmm_core::pack_write::write_pack_gui_as(
                &path,
                game,
                Vec::new(),
                None,
                &whmm_core::pack_write::RewriteOptions::default(),
                false,
                || Ok(()),
            )
            .map_err(writer_error)?;
            backend.app().note_programmatic_pack_write(&path);
            Ok(PackCreateEmptyResult { saved_path: path })
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedPackFile {
    #[specta(type = String)]
    name: JsTextOwned,
    bytes_base64: String,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackWriteGeneratedArgs {
    path: String,
    game: String,
    files: Vec<GeneratedPackFile>,
}

/// Writes a complete generated pack and drops the cached reader of the path, keeping pending viewer edits.
fn write_entries(
    backend: &Backend,
    path: &str,
    game: PackGame,
    entries: Vec<whmm_core::pack_write::PackWriteEntry>,
) -> Result<(), CommandError> {
    let packs = &backend.shared.packs;
    let slot = packs.slot(path)?;
    let _saving = packs
        .save_gate
        .lock()
        .map_err(|_| CommandError::internal("pack save gate poisoned"))?;
    let operation = slot
        .lock()
        .map_err(|_| CommandError::internal("pack slot poisoned"))?
        .operation
        .clone();
    let _operation = operation
        .lock()
        .map_err(|_| CommandError::internal("pack operation poisoned"))?;
    let mut state = slot
        .lock()
        .map_err(|_| CommandError::internal("pack slot poisoned"))?;
    whmm_core::pack_write::write_pack_gui_as(
        path,
        game,
        entries,
        None,
        &whmm_core::pack_write::RewriteOptions::default(),
        true,
        || Ok(()),
    )
    .map_err(writer_error)?;
    state.reader = Arc::default();
    state.staging.source_replaced =
        !state.staging.upserts.is_empty() || !state.staging.deleted.is_empty();
    drop(state);
    packs.forget_empty_slot(path, &slot);
    Ok(())
}

/// The generated files of a Rust save (name, bytes) written as a new pack.
pub(crate) fn write_generated(
    backend: &Backend,
    path: String,
    game: PackGame,
    files: Vec<(Vec<u16>, Vec<u8>)>,
) -> Result<(), CommandError> {
    let entries = files
        .into_iter()
        .map(|(name, bytes)| {
            if name.is_empty() || name.contains(&0) {
                return Err(CommandError::invalid_args(format!(
                    "{}: Invalid packed filename",
                    String::from_utf16_lossy(&name)
                )));
            }
            Ok(whmm_core::pack_write::PackWriteEntry::generated_buffer(name, bytes))
        })
        .collect::<Result<_, _>>()?;
    write_entries(backend, &path, game, entries)
}

#[cfg(any(test, feature = "test-harness"))]
/// Publishes a complete generated pack without discarding pending viewer edits.
pub async fn pack_write_generated(
    ctx: CommandContext,
    args: PackWriteGeneratedArgs,
) -> Result<PackCreateEmptyResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_heavy(move || {
            let path = args.path;
            let mut entries = Vec::with_capacity(args.files.len());
            for file in args.files {
                let name = &file.name.0;
                let file_error = |message: &str| {
                    CommandError::invalid_args(format!(
                        "{}: {message}",
                        String::from_utf16_lossy(name)
                    ))
                };
                if name.is_empty() || name.contains(&0) {
                    return Err(file_error("Invalid packed filename"));
                }
                let bytes = whmm_core::db::base64_decode(&file.bytes_base64)
                    .map_err(|error| file_error(&error.to_string()))?;
                if base64(&bytes) != file.bytes_base64 {
                    return Err(file_error("Invalid base64 value"));
                }
                if bytes.len() > i32::MAX as usize {
                    return Err(file_error("Packed file exceeds the size limit"));
                }
                entries.push(whmm_core::pack_write::PackWriteEntry::generated_buffer(
                    file.name.0,
                    bytes,
                ));
            }
            write_entries(&backend, &path, game, entries)?;
            Ok(PackCreateEmptyResult { saved_path: path })
        })
        .await?
}

/// Atomically commits one text flow while leaving the viewer's staging overlay untouched.
pub async fn pack_write_committed_flow(
    ctx: CommandContext,
    args: PackWriteCommittedFlowArgs,
) -> Result<PackWriteCommittedFlowResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_heavy(move || {
            let path = args.path;
            let slot = backend.shared.packs.slot(&path)?;
            let _saving = backend
                .shared
                .packs
                .save_gate
                .lock()
                .map_err(|_| CommandError::internal("pack save gate poisoned"))?;
            let operation = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .operation
                .clone();
            let _operation = operation
                .lock()
                .map_err(|_| CommandError::internal("pack operation poisoned"))?;
            let exists = std::fs::symlink_metadata(&path).is_ok();
            let staging = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .staging
                .clone();
            let reader = if exists {
                Some(backend.shared.packs.open_slot(&path, game, &slot)?)
            } else {
                None
            };
            let requested_key = normalize_pack_file_path_key(&args.name);
            let deleted = staging
                .deleted
                .iter()
                .map(|name| normalize_pack_file_path_key(name))
                .collect::<std::collections::HashSet<_>>();
            let existing_name = reader
                .as_ref()
                .and_then(|pack| {
                    pack.sorted()
                        .find(|(_, entry)| {
                            normalize_pack_file_path_key(&entry.name) == requested_key
                                && !deleted.contains(&normalize_pack_file_path_key(&entry.name))
                        })
                        .map(|(_, entry)| entry.name.clone())
                })
                .or_else(|| {
                    staging
                        .upserts
                        .iter()
                        .find(|file| normalize_pack_file_path_key(&file.name) == requested_key)
                        .map(|file| file.name.clone())
                });
            if existing_name.is_some() && !args.overwrite_existing {
                return Ok(PackWriteCommittedFlowResult {
                    saved_path: path,
                    flow_name: existing_name.unwrap(),
                    already_exists: true,
                });
            }
            let name = existing_name.unwrap_or(args.name);
            let expected = reader.as_ref().map(|pack| pack.stamp);
            let source_path = path.clone();
            let additions = vec![whmm_core::pack_write::PackWriteEntry::buffer(
                name.clone(),
                args.text.into_bytes(),
                false,
            )];
            let options = whmm_core::pack_write::RewriteOptions {
                replace_duplicates: true,
                ..Default::default()
            };
            whmm_core::pack_write::write_pack_gui_as(
                &path,
                game,
                additions,
                reader.as_ref().map(|pack| pack.reader()),
                &options,
                exists,
                move || {
                    if expected.is_some_and(|stamp| stamp_of(&source_path).ok() != Some(stamp)) {
                        return Err(whmm_core::pack_write::PackSaveError::SourceChanged);
                    }
                    Ok(())
                },
            )
            .map_err(writer_error)?;
            let mut state = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?;
            state.reader = Arc::default();
            Ok(PackWriteCommittedFlowResult {
                saved_path: path,
                flow_name: name,
                already_exists: false,
            })
        })
        .await?
}

pub(crate) fn writer_error(error: whmm_core::pack_write::PackSaveError) -> CommandError {
    match error {
        PackSaveError::TargetExists => CommandError::new(
            "PACK_TARGET_EXISTS",
            "Pack file already exists at the save destination",
        ),
        PackSaveError::TargetLocked(error) => CommandError::new(
            "PACK_TARGET_LOCKED",
            format!("Pack save failed: {}", error.0),
        ),
        PackSaveError::SourceChanged => CommandError::new(
            "PACK_SOURCE_CHANGED",
            "Pack source changed after staging; reload it before saving",
        ),
        PackSaveError::Write(error) => {
            // PackError carries the formatted std::io::Error, including its raw OS code.
            let disk_full = if cfg!(windows) {
                error.0.ends_with("(os error 112)") || error.0.ends_with("(os error 39)")
            } else {
                error.0.ends_with("(os error 28)")
            };
            if disk_full {
                CommandError::new("PACK_DISK_FULL", error.0)
            } else {
                CommandError::internal(format!("Pack save failed: {}", error.0))
            }
        }
    }
}

pub async fn pack_save(
    ctx: CommandContext,
    args: PackSaveArgs,
) -> Result<PackSaveResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_heavy(move || {
            let source_is_memory = args.path.starts_with("memory://");
            let destination = args
                .destination
                .as_deref()
                .unwrap_or(&args.path)
                .to_string();
            let explicit_destination = args.destination.is_some();
            let same_source =
                explicit_destination && !source_is_memory && same_path(&destination, &args.path);
            let save_as = explicit_destination && !same_source;
            if !save_as && source_is_memory {
                return Err(CommandError::invalid_args(
                    "Memory packs must use Save As to specify a destination",
                ));
            }
            let _saving = backend
                .shared
                .packs
                .save_gate
                .lock()
                .map_err(|_| CommandError::internal("pack save gate poisoned"))?;
            let source_slot = backend.shared.packs.slot(&args.path)?;
            let operation = source_slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .operation
                .clone();
            let _operation = operation
                .lock()
                .map_err(|_| CommandError::internal("pack operation poisoned"))?;
            let staging = source_slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .staging
                .clone();
            let no_edits = staging.upserts.is_empty() && staging.deleted.is_empty();
            if explicit_destination
                && !args.overwrite
                && Path::new(&destination).symlink_metadata().is_ok()
            {
                return Err(writer_error(
                    whmm_core::pack_write::PackSaveError::TargetExists,
                ));
            }
            if same_source && no_edits {
                stamp_of(&args.path)?;
                return Ok(PackSaveResult {
                    saved_path: destination,
                    replaced_original: false,
                });
            }
            if no_edits && !save_as {
                return Err(CommandError::invalid_args(
                    "No unsaved files found for this pack",
                ));
            }
            if staging.source_replaced
                || staging
                    .source_stamp
                    .is_some_and(|stamp| stamp_of(&args.path).ok() != Some(stamp))
            {
                return Err(writer_error(
                    whmm_core::pack_write::PackSaveError::SourceChanged,
                ));
            }
            let reader = if source_is_memory {
                None
            } else {
                Some(
                    backend
                        .shared
                        .packs
                        .open_slot(&args.path, game, &source_slot)?,
                )
            };
            if let Some(reader) = &reader {
                let current = stamp_of(&args.path).map_err(|_| {
                    CommandError::new(
                        "PACK_SOURCE_CHANGED",
                        "Pack source changed after staging; reload it before saving",
                    )
                })?;
                if current != reader.stamp
                    || staging.source_stamp.is_some_and(|stamp| stamp != current)
                {
                    return Err(CommandError::new(
                        "PACK_SOURCE_CHANGED",
                        "Pack source changed after staging; reload it before saving",
                    ));
                }
            }
            if save_as && staging.upserts.is_empty() && staging.deleted.is_empty() {
                let source = reader.as_ref().ok_or_else(|| {
                    CommandError::invalid_args("Cannot copy a memory pack with no staged files")
                })?;
                let expected = source.stamp;
                let source_path = args.path.clone();
                whmm_core::pack_write::copy_pack_atomic(
                    &args.path,
                    &destination,
                    args.overwrite,
                    move || {
                        if stamp_of(&source_path).ok() != Some(expected) {
                            return Err(whmm_core::pack_write::PackSaveError::SourceChanged);
                        }
                        Ok(())
                    },
                )
                .map_err(writer_error)?;
            } else {
                let mut additions: Vec<_> = staging
                    .upserts
                    .iter()
                    .map(|f| {
                        whmm_core::pack_write::PackWriteEntry::buffer(
                            f.name.clone(),
                            f.bytes.to_vec(),
                            false,
                        )
                    })
                    .collect();
                additions.sort_by(|a, b| compare_packed_file_names(&a.name, &b.name));
                let options = whmm_core::pack_write::RewriteOptions {
                    replace_duplicates: true,
                    removed_file_names: staging.deleted.clone(),
                    ..Default::default()
                };
                let expected = reader.as_ref().map(|source| source.stamp);
                let source_path = args.path.clone();
                whmm_core::pack_write::write_pack_gui_as(
                    &destination,
                    game,
                    additions,
                    reader.as_ref().map(|r| r.reader()),
                    &options,
                    args.overwrite || !save_as,
                    move || {
                        if expected
                            .is_some_and(|expected| stamp_of(&source_path).ok() != Some(expected))
                        {
                            return Err(whmm_core::pack_write::PackSaveError::SourceChanged);
                        }
                        Ok(())
                    },
                )
                .map_err(writer_error)?;
            }
            let mut slot = source_slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?;
            slot.staging = Staging::default();
            if !save_as {
                slot.reader = Arc::default();
            }
            drop(slot);
            if !no_edits {
                let saved = SavedStaging {
                    files: staged_state(&staging).upserts,
                    deleted: staging.deleted.clone(),
                    replaced_original: !save_as,
                };
                report_staging(&backend, &args.path, &Staging::default(), Some(saved));
            }
            if save_as {
                backend.shared.packs.invalidate(&destination);
            }
            backend.app().note_programmatic_pack_write(&destination);
            Ok(PackSaveResult {
                saved_path: destination,
                replaced_original: !save_as,
            })
        })
        .await?
}
