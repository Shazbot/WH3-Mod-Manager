//! Global search as a backend command (S2a). The engine lives in `whmm-search`; this module is the adapter: argument
//! mapping, the vanilla cache readers from the F2 registry, the bundled schema, events and cancellation. The app's
//! global search handler calls it since S2b (`src/backend/globalSearch.ts`).
use serde::{Deserialize, Serialize};
use whmm_core::pack::PackGame;
use whmm_search::{
    LocSearchIn, SearchInput, SearchProgress, SearchResponse, SearchResult, SearchTarget, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_RESULTS,
    DEFAULT_MAX_RESULTS_PER_FILE, DEFAULT_MAX_RESULTS_PER_TARGET,
};

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::compat::load_schema;
use crate::error::CommandError;
use crate::events::{BackendEvent, WindowTarget};
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::vanilla_cache::{db_reader, loc_reader};
use crate::vanilla_pack_cache::{resolve_index, VanillaPackIndexArg};

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSearchArgs {
    /// Echoed on every event and in the response, so a stale run can be ignored.
    pub search_id: String,
    pub query: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub regex: bool,
    #[serde(default)]
    pub loc_search_in: Option<LocSearchIn>,
    #[serde(default)]
    pub max_results: Option<f64>,
    #[serde(default)]
    pub max_results_per_target: Option<f64>,
    #[serde(default)]
    pub max_results_per_file: Option<f64>,
    #[serde(default)]
    pub max_file_bytes: Option<f64>,
    /// Resolved by the TypeScript `resolveSearchTargets` (it needs the app's catalog), in search order.
    pub targets: Vec<SearchTarget>,
    /// Game id (`wh3`, `wh2`, ...).
    pub game: String,
    /// `schema_<game>.json.zst`; needed to search the DB tables of a pack. Without it every table counts as having no schema.
    #[serde(default)]
    pub schema_path: Option<String>,
    /// The vanilla DB cache (`WDBC`). A missing or unusable one gives the "Base game DB cache unavailable." warning.
    #[serde(default)]
    pub vanilla_db_cache_path: Option<String>,
    /// The vanilla loc cache (`WLCC`).
    #[serde(default)]
    pub vanilla_loc_cache_path: Option<String>,
    /// The vanilla pack file index (`WVPI`): null when none can exist; unconfirmed behaves like a missing index.
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
    /// `getVanillaPackPathsInLoadOrder()`.
    #[serde(default)]
    pub vanilla_pack_paths_in_load_order: Vec<String>,
    /// Test seam: rigid model scan window in bytes (default 4 MiB).
    #[serde(default)]
    pub byte_scan_chunk_bytes: Option<f64>,
    /// Test seam: rigid model scan window overlap in bytes (default 64 KiB).
    #[serde(default)]
    pub byte_scan_overlap_bytes: Option<f64>,
}

/// `GlobalSearchProgress`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSearchProgressEvent {
    pub request_id: Option<String>,
    pub search_id: String,
    #[serde(flatten)]
    pub progress: SearchProgress,
}

impl BackendEvent for GlobalSearchProgressEvent {
    const NAME: &'static str = "global_search_progress";
}

/// `GlobalSearchResultBatch`: up to 200 results, or whatever arrived in 250 ms.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSearchResultsEvent {
    pub request_id: Option<String>,
    pub search_id: String,
    pub results: Vec<SearchResult>,
}

impl BackendEvent for GlobalSearchResultsEvent {
    const NAME: &'static str = "global_search_results";
}

/// `setGlobalSearchProgress` of a desktop window.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WindowProgress<'a> {
    #[serde(flatten)]
    progress: &'a SearchProgress,
    search_id: &'a str,
}

/// `setGlobalSearchResults` of a desktop window.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WindowResults<'a> {
    search_id: &'a str,
    results: &'a [SearchResult],
}

fn window_payload(payload: &impl Serialize) -> String {
    serde_json::to_string(payload).expect("serialize search event")
}

struct Sink {
    ctx: CommandContext,
    search_id: String,
    window: Option<WindowTarget>,
}

impl whmm_search::Report for Sink {
    fn progress(&self, progress: &SearchProgress) {
        if let Some(window) = self.window {
            let payload = window_payload(&WindowProgress { progress, search_id: &self.search_id });
            self.ctx.backend().shared.sink.emit_window(window, "setGlobalSearchProgress", payload);
            return;
        }
        self.ctx.emit(&GlobalSearchProgressEvent {
            request_id: self.ctx.request_id().map(str::to_string),
            search_id: self.search_id.clone(),
            progress: progress.clone(),
        });
    }

    fn results(&self, batch: &[SearchResult]) {
        if let Some(window) = self.window {
            if self.ctx.is_cancelled() {
                return;
            }
            let payload = window_payload(&WindowResults { search_id: &self.search_id, results: batch });
            self.ctx.backend().shared.sink.emit_window(window, "setGlobalSearchResults", payload);
            return;
        }
        self.ctx.emit(&GlobalSearchResultsEvent {
            request_id: self.ctx.request_id().map(str::to_string),
            search_id: self.search_id.clone(),
            results: batch.to_vec(),
        });
    }

    fn cancelled(&self) -> bool {
        self.ctx.is_cancelled()
    }
}

fn byte_count(value: Option<f64>, default: usize) -> usize {
    value.filter(|v| v.is_finite() && *v >= 0.0).map_or(default, |v| v as usize)
}

#[cfg(any(test, feature = "test-harness"))]
/// Runs a global search over resolved targets. Events: `global_search_progress`, `global_search_results`. A cancelled
/// run returns `canceled: true` with the results so far, like the TypeScript; it is not a `CANCELLED` error.
#[specta::specta]
pub async fn global_search(ctx: CommandContext, args: GlobalSearchArgs) -> Result<SearchResponse, CommandError> {
    run_global_search(ctx, args, None).await
}

pub(crate) async fn run_global_search(ctx: CommandContext, args: GlobalSearchArgs, window: Option<WindowTarget>) -> Result<SearchResponse, CommandError> {
    let game = PackGame::from_id(&args.game).ok_or_else(|| CommandError::invalid_args(format!("Unknown game {}", args.game)))?;
    for target in &args.targets {
        if target.kind == whmm_search::TargetKind::Pack && target.path.is_none() {
            return Err(CommandError::invalid_args("A pack target needs a path"));
        }
    }
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            let registry = &ctx.backend().shared.caches;
            let schema = match args.schema_path.as_deref() {
                Some(path) => Some(load_schema(path)?),
                None => None,
            };
            let vanilla_db = args.vanilla_db_cache_path.as_deref().and_then(|p| db_reader(registry, p).ok());
            let vanilla_loc = args.vanilla_loc_cache_path.as_deref().and_then(|p| loc_reader(registry, p).ok());
            // Resolved whenever main sent an index (as before, when a path was opened the same way); unconfirmed gives the
            // missing-index warning and no vanilla file hits.
            let vanilla_index = resolve_index(registry, args.vanilla_pack_index.as_ref()).index().cloned();
            let input = SearchInput {
                search_id: args.search_id.clone(),
                query: args.query.encode_utf16().collect(),
                case_sensitive: args.case_sensitive,
                regex: args.regex,
                loc_search_in: args.loc_search_in.unwrap_or_default(),
                max_results: args.max_results.unwrap_or(DEFAULT_MAX_RESULTS),
                max_results_per_target: args.max_results_per_target.unwrap_or(DEFAULT_MAX_RESULTS_PER_TARGET),
                max_results_per_file: args.max_results_per_file.unwrap_or(DEFAULT_MAX_RESULTS_PER_FILE),
                max_file_bytes: args.max_file_bytes.unwrap_or(DEFAULT_MAX_FILE_BYTES),
                targets: args.targets,
                game,
                schema,
                vanilla_db,
                vanilla_loc,
                vanilla_index,
                vanilla_pack_paths: args.vanilla_pack_paths_in_load_order,
                byte_chunk_bytes: byte_count(args.byte_scan_chunk_bytes, whmm_search::scan::DEFAULT_CHUNK_BYTES),
                byte_overlap_bytes: byte_count(args.byte_scan_overlap_bytes, whmm_search::scan::DEFAULT_OVERLAP_BYTES),
            };
            let sink = Sink { ctx, search_id: args.search_id, window };
            Ok::<_, CommandError>(whmm_search::run(&input, &sink))
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![global_search]
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};
    use whmm_search::{LocResult, MatchedIn, Stage};

    use super::*;

    #[test]
    fn window_events_carry_the_same_json_fields_as_the_value_they_replace() {
        let progress = SearchProgress {
            stage: Stage::Pack,
            targets_done: 1,
            targets_total: 2,
            files_scanned: 3,
            current_label: None,
            result_count: 4,
            elapsed_ms: 1.5,
        };
        let mut expected = serde_json::to_value(&progress).unwrap();
        expected["searchId"] = "s1".into();
        let sent = window_payload(&WindowProgress { progress: &progress, search_id: "s1" });
        assert_eq!(serde_json::from_str::<Value>(&sent).unwrap(), expected);

        let batch = [SearchResult::Loc(LocResult {
            pack_path: "a.pack".into(),
            pack_label: "a".into(),
            file_path: "text\\a.loc".into(),
            key: "k\"\u{1f600}".into(),
            value: "line\nbreak".into(),
            matched_in: MatchedIn::Value,
            match_start: 0,
            match_end: 4,
        })];
        let sent = window_payload(&WindowResults { search_id: "s1", results: &batch });
        assert_eq!(serde_json::from_str::<Value>(&sent).unwrap(), json!({"searchId": "s1", "results": batch}));
    }
}
