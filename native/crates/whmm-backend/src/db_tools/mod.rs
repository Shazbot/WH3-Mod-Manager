//! The pack viewer's table tools: compare with vanilla, find references, reference keys, row names and problem checks.
//!
//! One webview command (`app_db_table_tool`) carries all of them. `app/db_tools.rs` resolves the app state into a
//! [`ToolEnv`]; every tool is a plain synchronous function over [`Sources`], which reads tables with the viewer's
//! unsaved edits applied. The TypeScript side of each tool is in `src/dbTableTools/`.
pub(crate) mod check;
pub(crate) mod compare;
pub(crate) mod keys;
pub(crate) mod names;
pub(crate) mod references;
pub(crate) mod sources;

use serde::{Deserialize, Serialize};

use crate::error::CommandError;
use crate::registry::json_text;

pub(crate) use sources::{Sources, ToolEnv};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DbToolRequest {
    /// The pack whose table is open in the viewer.
    pub pack_path: String,
    pub request: DbTool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "tool", content = "args", rename_all = "camelCase")]
pub(crate) enum DbTool {
    CompareTable(compare::CompareTableArgs),
    FindReferences(references::FindReferencesArgs),
    ReferenceKeys(keys::ReferenceKeysArgs),
    RowNames(names::RowNamesArgs),
    CheckTables(check::CheckTablesArgs),
}

impl DbTool {
    /// Whether the tool reads the vanilla localisation cache, which may have to be built first.
    pub(crate) fn needs_localisation(&self) -> bool {
        matches!(self, Self::ReferenceKeys(_) | Self::RowNames(_) | Self::CheckTables(_))
    }
}

fn answer<T: Serialize>(value: Result<T, CommandError>) -> Result<String, CommandError> {
    json_text(&value?)
}

pub(crate) fn run_tool(env: &ToolEnv, tool: &DbTool) -> Result<String, CommandError> {
    let sources = Sources::new(env);
    match tool {
        DbTool::CompareTable(args) => answer(compare::compare_table(&sources, args)),
        DbTool::FindReferences(args) => answer(references::find_references(&sources, args)),
        DbTool::ReferenceKeys(args) => answer(keys::reference_keys(&sources, args)),
        DbTool::RowNames(args) => answer(names::row_names(&sources, args)),
        DbTool::CheckTables(args) => answer(check::check_tables(&sources, args)),
    }
}
