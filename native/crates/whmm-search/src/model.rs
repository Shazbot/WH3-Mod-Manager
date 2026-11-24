//! Wire types of the global search: the `GlobalSearchResponse` family of `src/globalSearch/types.ts`, in camelCase.
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use whmm_core::db::Schema;
use whmm_core::pack::PackGame;
use whmm_core::vanilla_db_cache::reader::VanillaDbCache;
use whmm_core::vanilla_loc_cache::reader::VanillaLocCache;
use whmm_core::vanilla_pack_index::VanillaPackIndex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ResultKind {
    Db,
    Loc,
    Text,
    RigidModel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum TargetKind {
    Vanilla,
    Pack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LocSearchIn {
    Keys,
    Values,
    #[default]
    Both,
}

/// One search target, already resolved by the TypeScript `resolveSearchTargets` (it needs the app's catalog).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchTarget {
    pub kind: TargetKind,
    #[serde(default)]
    pub path: Option<String>,
    pub label: String,
    pub kinds: Vec<ResultKind>,
    #[serde(default)]
    pub has_unsaved_changes: Option<bool>,
}

impl SearchTarget {
    pub fn wants(&self, kind: ResultKind) -> bool {
        self.kinds.contains(&kind)
    }
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbResult {
    pub pack_path: String,
    pub pack_label: String,
    pub packed_file_path: String,
    pub db_name: String,
    pub db_subname: String,
    pub db_folder: String,
    pub column_name: String,
    pub row_index: u32,
    pub value: String,
    pub match_start: u32,
    pub match_end: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum MatchedIn {
    Key,
    Value,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocResult {
    pub pack_path: String,
    pub pack_label: String,
    pub file_path: String,
    pub key: String,
    pub value: String,
    pub matched_in: MatchedIn,
    pub match_start: u32,
    pub match_end: u32,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TextResult {
    pub pack_path: String,
    pub pack_label: String,
    pub file_path: String,
    pub line: u32,
    pub column: u32,
    pub offset: u32,
    pub excerpt: String,
    pub match_start_in_excerpt: i32,
    pub match_end_in_excerpt: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum RigidEncoding {
    Utf8,
    Utf16le,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RigidModelResult {
    pub pack_path: String,
    pub pack_label: String,
    pub file_path: String,
    pub offset: u32,
    pub encoding: RigidEncoding,
    pub excerpt: String,
    pub match_start_in_excerpt: i32,
    pub match_end_in_excerpt: i32,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SearchResult {
    Db(DbResult),
    Loc(LocResult),
    Text(TextResult),
    RigidModel(RigidModelResult),
}

impl SearchResult {
    pub fn kind(&self) -> ResultKind {
        match self {
            Self::Db(_) => ResultKind::Db,
            Self::Loc(_) => ResultKind::Loc,
            Self::Text(_) => ResultKind::Text,
            Self::RigidModel(_) => ResultKind::RigidModel,
        }
    }
    pub fn pack_path(&self) -> &str {
        match self {
            Self::Db(r) => &r.pack_path,
            Self::Loc(r) => &r.pack_path,
            Self::Text(r) => &r.pack_path,
            Self::RigidModel(r) => &r.pack_path,
        }
    }
    /// The file a result lives in; a DB result names its table file.
    pub fn file_path(&self) -> &str {
        match self {
            Self::Db(r) => &r.packed_file_path,
            Self::Loc(r) => &r.file_path,
            Self::Text(r) => &r.file_path,
            Self::RigidModel(r) => &r.file_path,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ResultCounts {
    pub db: u32,
    pub loc: u32,
    pub text: u32,
    pub rigid_model: u32,
}

impl ResultCounts {
    pub fn bump(&mut self, kind: ResultKind) {
        match kind {
            ResultKind::Db => self.db += 1,
            ResultKind::Loc => self.loc += 1,
            ResultKind::Text => self.text += 1,
            ResultKind::RigidModel => self.rigid_model += 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum SkipReason {
    TooLarge,
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkippedFile {
    pub pack_path: String,
    pub file_path: String,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub success: bool,
    pub search_id: String,
    pub canceled: bool,
    pub truncated: bool,
    pub results: Vec<SearchResult>,
    pub counts: ResultCounts,
    pub targets_searched: u32,
    pub files_scanned: u32,
    pub skipped_files: Vec<SkippedFile>,
    pub warnings: Vec<String>,
    pub elapsed_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Planning,
    VanillaDb,
    VanillaLoc,
    Pack,
    Done,
}

/// `GlobalSearchProgress` without the ids the transport adds.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchProgress {
    pub stage: Stage,
    pub targets_done: u32,
    pub targets_total: u32,
    pub files_scanned: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_label: Option<String>,
    pub result_count: u32,
    pub elapsed_ms: f64,
}

/// Everything the engine needs, already resolved by the caller.
pub struct SearchInput {
    pub search_id: String,
    pub query: Vec<u16>,
    pub case_sensitive: bool,
    pub regex: bool,
    pub loc_search_in: LocSearchIn,
    pub max_results: f64,
    pub max_results_per_target: f64,
    pub max_results_per_file: f64,
    pub max_file_bytes: f64,
    pub targets: Vec<SearchTarget>,
    pub game: PackGame,
    pub schema: Option<Arc<Schema>>,
    pub vanilla_db: Option<Arc<VanillaDbCache>>,
    pub vanilla_loc: Option<Arc<VanillaLocCache>>,
    pub vanilla_index: Option<Arc<VanillaPackIndex>>,
    pub vanilla_pack_paths: Vec<String>,
    /// Rigid model scan window and overlap in bytes (test seam; the TypeScript defaults are 4 MiB and 64 KiB).
    pub byte_chunk_bytes: usize,
    pub byte_overlap_bytes: usize,
}

pub const DEFAULT_MAX_RESULTS: f64 = 5000.0;
pub const DEFAULT_MAX_RESULTS_PER_TARGET: f64 = 1000.0;
pub const DEFAULT_MAX_RESULTS_PER_FILE: f64 = 20.0;
/// Largest packed file the scanners read whole.
pub const DEFAULT_MAX_FILE_BYTES: f64 = 32.0 * 1024.0 * 1024.0;

/// Receives progress and result batches and answers the cancel poll.
pub trait Report: Sync {
    fn progress(&self, progress: &SearchProgress);
    fn results(&self, batch: &[SearchResult]);
    fn cancelled(&self) -> bool;
}
