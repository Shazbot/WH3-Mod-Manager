//! In-memory pack model shared by the checks.
use std::sync::Arc;

use whmm_core::db::CellValue;
use whmm_core::pack::PackReader;

/// One entry of a pack index.
#[derive(Debug, Clone)]
pub struct FileInfo {
    pub name: String,
    pub file_size: u32,
    /// Index into the reader's entries.
    pub entry: u32,
}

/// A parsed live DB table (`db\<table>\<subname>`): the Rust twin of a `PackedFile` with `schemaFields`.
#[derive(Debug)]
pub struct LoadedTable {
    pub file_name: String,
    pub db_name: String,
    pub subname: String,
    /// Version declared by the table's preamble.
    pub version: Option<i32>,
    /// Complete rows, `schema.fields.len()` cells each.
    pub rows: Vec<Vec<CellValue>>,
    /// Cells of a trailing incomplete row (a table that failed to parse part way keeps what it read).
    pub tail: Vec<CellValue>,
}

impl LoadedTable {
    /// `schemaFields` is only set once the first cell parsed.
    pub fn has_cells(&self) -> bool {
        !self.rows.is_empty() || !self.tail.is_empty()
    }
}

pub struct PackData {
    pub name: String,
    pub path: String,
    /// The pack name is in the game's vanilla pack list (`appData.allVanillaPackNames`).
    pub is_vanilla: bool,
    pub reader: Option<Arc<PackReader>>,
    /// Sorted by name in UTF-16 order for mods; vanilla packs keep index order (only membership is used).
    pub files: Vec<FileInfo>,
    pub tables: Vec<Arc<LoadedTable>>,
}
