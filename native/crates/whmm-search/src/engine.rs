//! `runGlobalSearch` (the retired `src/globalSearch/run.ts`): the orchestration of targets and stages.
use std::time::Instant;

use whmm_core::pack::{PackReader, DEFAULT_MAX_INDEX_BYTES};

use crate::matcher::{Matcher, MAX_QUERY_LENGTH};
use crate::model::*;
use crate::pack::{search_pack_db, search_pack_files, search_pack_loc, wanted_files, Input};
use crate::state::{State, Status};
use crate::vanilla::{search_vanilla_db, search_vanilla_files, search_vanilla_loc};

fn failure(input: &SearchInput, error: &str) -> SearchResponse {
    SearchResponse {
        success: false,
        search_id: input.search_id.clone(),
        canceled: false,
        truncated: false,
        results: Vec::new(),
        counts: ResultCounts::default(),
        targets_searched: 0,
        files_scanned: 0,
        skipped_files: Vec::new(),
        warnings: Vec::new(),
        elapsed_ms: 0.0,
        error: Some(error.to_string()),
    }
}

/// `searchPackTarget`.
fn search_pack_target(state: &mut State<'_>, target: &SearchTarget, target_id: &str, input: &Input<'_>) -> Status {
    let path = target.path.clone().unwrap_or_default();
    let label = target.label.as_str();
    let needs_db = target.wants(ResultKind::Db);
    let needs_loc = target.wants(ResultKind::Loc);
    let wants_files = target.wants(ResultKind::Text) || target.wants(ResultKind::RigidModel);
    let open = PackReader::open(&path, state.input.game, DEFAULT_MAX_INDEX_BYTES);
    if needs_db || needs_loc {
        // `readPack` logs a pack it cannot read and returns an empty one: nothing to search, and no warning.
        if let Ok(reader) = &open {
            if needs_db {
                let status = search_pack_db(state, target_id, label, &path, reader, input);
                if status != Status::Complete {
                    return status;
                }
            }
            if needs_loc {
                let status = search_pack_loc(state, target_id, label, &path, reader, input);
                if status != Status::Complete {
                    return status;
                }
            }
        }
    }
    if wants_files {
        match &open {
            Ok(reader) => {
                let units = wanted_files(reader, target.wants(ResultKind::Text), target.wants(ResultKind::RigidModel), None);
                return search_pack_files(state, target_id, label, &path, reader, &units, input);
            }
            Err(e) => {
                // A missing file fails when the visitor opens it; an unreadable index is an empty pack.
                if !std::path::Path::new(&path).exists() {
                    state.add_warning(format!("{label}: could not read pack ({}).", e.0));
                }
                return if state.is_canceled() { Status::Canceled } else { Status::Complete };
            }
        }
    }
    if state.is_canceled() { Status::Canceled } else { Status::Complete }
}

/// Runs one complete global search request.
pub fn run(input: &SearchInput, report: &dyn Report) -> SearchResponse {
    let start = Instant::now();
    let matcher = Matcher::new(&input.query, input.case_sensitive, input.regex);
    if matcher.is_empty() {
        return failure(input, "Search query is empty.");
    }
    if input.regex && !matcher.is_valid_regex() {
        return failure(input, "Search query is not a valid regular expression.");
    }
    if input.query.len() > MAX_QUERY_LENGTH {
        return failure(input, "Search query is too long.");
    }

    let mut state = State::new(input, report, start);
    state.report_stage(Stage::Planning, 0, None);
    let work = Input {
        matcher: &matcher,
        report,
        schema: input.schema.as_deref(),
        max_per_file: input.max_results_per_file,
        max_file_bytes: input.max_file_bytes,
        loc_search_in: input.loc_search_in,
        chunk_bytes: input.byte_chunk_bytes,
        overlap_bytes: input.byte_overlap_bytes,
    };

    let mut canceled = false;
    let mut error: Option<String> = None;
    for (index, target) in input.targets.iter().enumerate() {
        if state.is_canceled() {
            canceled = true;
            break;
        }
        let target_id = match target.kind {
            TargetKind::Vanilla => "vanilla".to_string(),
            TargetKind::Pack => target.path.clone().unwrap_or_default().to_lowercase(),
        };
        state.targets_searched += 1;
        if target.kind == TargetKind::Pack && target.has_unsaved_changes == Some(true) {
            state.add_warning(format!("{}: unsaved viewer changes are not included; search uses saved data.", target.label));
        }
        let index = index as u32;
        state.report_stage(if target.kind == TargetKind::Vanilla { Stage::VanillaDb } else { Stage::Pack }, index, Some(&target.label));

        let mut status = Status::Complete;
        let outcome: Result<(), String> = (|| {
            if target.kind == TargetKind::Vanilla {
                if target.wants(ResultKind::Db) {
                    state.report_stage(Stage::VanillaDb, index, Some("Vanilla DB"));
                    status = search_vanilla_db(&mut state, &matcher, &target_id)?;
                }
                if status == Status::Complete && target.wants(ResultKind::Loc) {
                    state.report_stage(Stage::VanillaLoc, index, Some("Vanilla localisation"));
                    status = search_vanilla_loc(&mut state, &matcher, &target_id)?;
                }
                if status == Status::Complete && (target.wants(ResultKind::Text) || target.wants(ResultKind::RigidModel)) {
                    state.report_stage(Stage::Pack, index, Some("Vanilla files"));
                    status = search_vanilla_files(&mut state, target, &target_id, &work)?;
                }
            } else {
                status = search_pack_target(&mut state, target, &target_id, &work);
            }
            Ok(())
        })();
        if let Err(message) = outcome {
            error = Some(message);
            break;
        }
        if status == Status::Canceled || state.is_canceled() {
            canceled = true;
            break;
        }
        if state.global_limit_reached {
            break;
        }
        state.report_stage(Stage::Pack, index + 1, Some(&target.label));
    }
    state.flush();

    if let Some(message) = error {
        return SearchResponse {
            success: false,
            search_id: input.search_id.clone(),
            canceled: false,
            truncated: false,
            counts: state.counts,
            targets_searched: state.targets_searched,
            files_scanned: state.files_scanned,
            skipped_files: std::mem::take(&mut state.skipped_files),
            warnings: std::mem::take(&mut state.warnings),
            elapsed_ms: state.elapsed_ms(),
            results: std::mem::take(&mut state.results),
            error: Some(message),
        };
    }

    state.report_stage(Stage::Done, input.targets.len() as u32, if canceled { Some("Search stopped early") } else { None });
    SearchResponse {
        success: true,
        search_id: input.search_id.clone(),
        canceled,
        truncated: state.truncated,
        counts: state.counts,
        targets_searched: state.targets_searched,
        files_scanned: state.files_scanned,
        skipped_files: std::mem::take(&mut state.skipped_files),
        warnings: std::mem::take(&mut state.warnings),
        elapsed_ms: state.elapsed_ms(),
        results: std::mem::take(&mut state.results),
        error: None,
    }
}
