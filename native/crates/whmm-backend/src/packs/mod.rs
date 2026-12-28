//! The open-pack model of the pack viewer/editor: an in-memory registry of open packs and the commands that read,
//! stage, rename and save through it.
//!
//! **Model.** `PackRegistry` (in `Shared.packs`) maps a normalised pack path to a [`Slot`]: the open pack (the
//! reader and index of one version of the file, plus the table files parsed so far, keyed by name) and a staging
//! area with the edits not saved yet (staged files, deleted paths).
//!
//! **Staleness.** Every command re-stats the pack. The open pack remembers the size and modification time it was
//! opened at; when either differs the parsed tables are dropped and the pack is reopened (a pack rewritten with the
//! same size inside one timestamp tick is not noticed; `pack_invalidate` forces it). The staging area survives a
//! reopen, because staged edits do not depend on the bytes on disk.

mod files;
mod registry;
mod rename;
mod save;
mod staging;
mod tables;
mod view;

use serde::Deserialize;
use whmm_core::pack::PackGame;

#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

pub use self::files::{pack_read_file, pack_rows_for_save, PackReadFileArgs, PackRowsForSaveArgs};
pub(crate) use self::registry::{stamp_of, view_schema, OpenPack, PackRegistry, ReverseRefIndexKey};
#[cfg(test)]
pub(crate) use self::registry::ReverseRefIndexCache;
pub use self::registry::{pack_close, pack_invalidate};
pub use self::rename::{pack_bulk_rename, PackBulkRenameArgs};
pub use self::save::{
    pack_create_empty, pack_save, pack_write_committed_flow, PackCreateEmptyArgs, PackSaveArgs,
    PackWriteCommittedFlowArgs,
};
pub(crate) use self::save::{write_generated, writer_error};
pub use self::staging::{
    pack_discard, pack_stage, pack_staged_view, pack_staging, PackStageArgs, PackStageOperation, PackStagedViewArgs,
};
#[allow(unused_imports)]
pub(crate) use self::staging::{StagedTable, StagedTables};
pub(crate) use self::tables::{read_db_table, read_loc_table};
pub(crate) use self::view::{files_list, read_flow_entries};
pub use self::view::{pack_view, PackSelector, PackViewArgs};
#[cfg(any(test, feature = "test-harness"))]
use self::registry::pack_open;
#[cfg(any(test, feature = "test-harness"))]
use self::save::pack_write_generated;
#[cfg(any(test, feature = "test-harness"))]
use self::view::pack_files_list;

// ---------------------------------------------------------------------------------------------------------------
// Paths

const DB_ROOTS: [&str; 2] = ["db", "unusedtables"];

/// `parseDBTablePath` of the viewer: the root folder, table folder and the rest, for the folders the viewer treats as
/// DB tables; loc files have their own rule and no schema table, so they are not described here.
pub(crate) fn parse_db_table_path(name: &str) -> Option<(&str, &str, &str)> {
    for folder in DB_ROOTS {
        let Some(rest) = name.strip_prefix(folder).and_then(|r| r.strip_prefix('\\')) else {
            continue;
        };
        let separator = rest.find('\\')?;
        if separator < 1 {
            return None;
        }
        let (db_name, subname) = (&rest[..separator], &rest[separator + 1..]);
        if subname.is_empty() {
            return None;
        }
        return Some((folder, db_name, subname));
    }
    None
}

pub(super) fn is_loc_name(name: &str) -> bool {
    name.to_lowercase().ends_with(".loc")
}

pub(super) fn base_name(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

pub(crate) fn game_of(id: &str) -> Result<PackGame, CommandError> {
    PackGame::from_id(id).ok_or_else(|| CommandError::invalid_args(format!("Unknown game {id}")))
}

pub(crate) use whmm_core::db::base64_string as base64;

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackPathArgs {
    pub path: String,
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![
        pack_open,
        pack_view,
        pack_files_list,
        pack_bulk_rename,
        pack_read_file,
        pack_rows_for_save,
        pack_stage,
        pack_staging,
        pack_staged_view,
        pack_discard,
        pack_save,
        pack_create_empty,
        pack_write_generated,
        pack_write_committed_flow,
        pack_close,
        pack_invalidate
    ]
}

#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod save_tests;
