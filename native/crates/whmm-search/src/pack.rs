//! Searching one pack: DB tables, loc files and text / rigid model files (`searchDb.ts`, `searchFiles.ts`).
//!
//! Work is read, decoded and scanned in parallel, a wave of units at a time, and then committed in the order the
//! TypeScript visits them with the TypeScript limits, so results, marks and skips are identical. A wave is the unit of
//! wasted work once a target or global stop is reached.
use rayon::prelude::*;
use whmm_core::pack::{PackReader, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};
use whmm_core::search_prefilter::{is_rigid_path, is_text_path, normalize_name};
use whmm_compat::js::cmp_utf16;

use crate::matcher::Matcher;
use crate::model::*;
use crate::scan::{scan_bytes, scan_packed_text, ByteEncoding, ByteMatch, Scan, TextMatch, MAX_EXCERPT_LENGTH};
use crate::state::{Outcome, State, Status};
use crate::tables::{parse_db_table_path, parse_loc_rows, parse_pack_table, resolve_search_field_value};
use crate::units::{encode, to_string};

pub fn pack_label_from_path(path: &str) -> String {
    let label = path.rsplit(['\\', '/']).next().unwrap_or("");
    if label.is_empty() { path.to_string() } else { label.to_string() }
}

/// The most results a file can still contribute: `maxResultsPerFile` accepted plus the one that proves there are more.
fn per_file_cap(max_per_file: f64) -> usize {
    max_per_file.clamp(0.0, 1e9) as usize + 1
}

fn wave_size() -> usize {
    rayon::current_num_threads().max(2)
}

/// Runs `work` over `units` a wave at a time and feeds the outcomes to `commit` in order until it returns `false`.
/// Returns `false` when `commit` stopped the walk.
fn ordered<U: Sync, R: Send>(units: &[U], work: impl Fn(&U) -> R + Sync + Send, mut commit: impl FnMut(&U, R) -> bool) -> bool {
    for wave in units.chunks(wave_size()) {
        let outcomes: Vec<R> = wave.par_iter().map(&work).collect();
        for (unit, outcome) in wave.iter().zip(outcomes) {
            if !commit(unit, outcome) {
                return false;
            }
        }
    }
    true
}

// ---------------------------------------------------------------------------------------------------------------
// DB tables

struct DbHit {
    row: u32,
    column: usize,
    value: Vec<u16>,
    start: usize,
    end: usize,
}

enum TableOutcome {
    /// No cells: no schema, a failed preamble, a failed first cell or a read failure.
    NoSchema,
    Scanned { columns: Vec<String>, hits: Vec<DbHit> },
}

fn scan_table(reader: &PackReader, entry: usize, name: &str, db_name: &str, state: &Input<'_>) -> TableOutcome {
    if state.cancelled() {
        return TableOutcome::NoSchema;
    }
    let Some(schema) = state.schema else { return TableOutcome::NoSchema };
    let Ok(payload) = reader.read_payload(entry, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES) else {
        log::warn!("search: cannot read {name}");
        return TableOutcome::NoSchema;
    };
    let Some(table) = parse_pack_table(&payload, db_name, schema) else { return TableOutcome::NoSchema };
    let columns: Vec<String> = table.fields.iter().map(|f| f.name.clone()).collect();
    let cap = per_file_cap(state.max_per_file);
    let mut hits = Vec::new();
    'rows: for (row_index, row) in table.rows.iter().enumerate() {
        for (column, cell) in row.iter().enumerate() {
            let value = resolve_search_field_value(&table.fields[column].field_type, cell);
            if !state.matcher.test(&value) {
                continue;
            }
            let Some((start, end)) = state.matcher.find(&value, 0) else { continue };
            hits.push(DbHit { row: row_index as u32, column, value, start, end });
            if hits.len() >= cap {
                break 'rows;
            }
        }
    }
    TableOutcome::Scanned { columns, hits }
}

/// What the workers need from the run.
pub struct Input<'a> {
    pub matcher: &'a Matcher,
    pub report: &'a dyn Report,
    pub schema: Option<&'a whmm_core::db::Schema>,
    pub max_per_file: f64,
    pub max_file_bytes: f64,
    pub loc_search_in: LocSearchIn,
    pub chunk_bytes: usize,
    pub overlap_bytes: usize,
}

impl Input<'_> {
    fn cancelled(&self) -> bool {
        self.report.cancelled()
    }
}

/// `searchPackDb`.
pub fn search_pack_db(state: &mut State<'_>, target_id: &str, label: &str, pack_path: &str, reader: &PackReader, input: &Input<'_>) -> Status {
    let mut units: Vec<(usize, String)> = reader
        .index()
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| parse_db_table_path(&e.name).is_some() && !e.name.to_lowercase().ends_with(".loc"))
        .map(|(i, e)| (i, e.name.clone()))
        .collect();
    units.sort_by(|a, b| cmp_utf16(&a.1, &b.1));

    let mut skipped_without_schema = 0u32;
    let mut status: Option<Status> = None;
    ordered(
        &units,
        |(entry, name)| {
            let parsed = parse_db_table_path(name).expect("filtered");
            scan_table(reader, *entry, name, parsed.name, input)
        },
        |(_, name), outcome| {
            if state.is_canceled() {
                status = Some(Status::Canceled);
                return false;
            }
            state.mark_file(target_id, pack_path, name);
            let TableOutcome::Scanned { columns, hits } = outcome else {
                skipped_without_schema += 1;
                return true;
            };
            let parsed = parse_db_table_path(name).expect("filtered");
            for hit in hits {
                let result = SearchResult::Db(DbResult {
                    pack_path: pack_path.to_string(),
                    pack_label: label.to_string(),
                    packed_file_path: name.clone(),
                    db_name: parsed.name.to_string(),
                    db_subname: parsed.subname.to_string(),
                    db_folder: parsed.folder.to_string(),
                    column_name: columns[hit.column].clone(),
                    row_index: hit.row,
                    value: to_string(&hit.value),
                    match_start: hit.start as u32,
                    match_end: hit.end as u32,
                });
                match state.add_result(target_id, result) {
                    Outcome::StopTarget => {
                        status = Some(Status::Stopped);
                        return false;
                    }
                    Outcome::StopFile => break,
                    Outcome::Continue => {}
                }
            }
            true
        },
    );
    if let Some(status) = status {
        return status;
    }
    if skipped_without_schema > 0 {
        state.add_warning(format!("{label}: {skipped_without_schema} DB table(s) skipped (no schema)."));
    }
    if state.is_canceled() { Status::Canceled } else { Status::Complete }
}

// ---------------------------------------------------------------------------------------------------------------
// Loc files

struct LocHit {
    entry: usize,
    key: Vec<u16>,
    value: Vec<u16>,
    matched_in: MatchedIn,
    start: usize,
    end: usize,
}

fn scan_loc(reader: &PackReader, entry: usize, input: &Input<'_>) -> Vec<LocHit> {
    if input.cancelled() {
        return Vec::new();
    }
    let Ok(payload) = reader.read_payload(entry, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES) else { return Vec::new() };
    let cap = per_file_cap(input.max_per_file);
    let mut hits = Vec::new();
    for (index, (key, value)) in parse_loc_rows(&payload).into_iter().enumerate() {
        if key.is_empty() {
            continue;
        }
        let search_keys = matches!(input.loc_search_in, LocSearchIn::Keys | LocSearchIn::Both);
        let search_values = matches!(input.loc_search_in, LocSearchIn::Values | LocSearchIn::Both);
        let mut found: Vec<(MatchedIn, usize, usize)> = Vec::new();
        if search_keys && input.matcher.test(&key) {
            if let Some((s, e)) = input.matcher.find(&key, 0) {
                found.push((MatchedIn::Key, s, e));
            }
        }
        if search_values && input.matcher.test(&value) {
            if let Some((s, e)) = input.matcher.find(&value, 0) {
                found.push((MatchedIn::Value, s, e));
            }
        }
        for (matched_in, start, end) in found {
            hits.push(LocHit { entry: index, key: key.clone(), value: value.clone(), matched_in, start, end });
        }
        if hits.len() >= cap {
            break;
        }
    }
    hits
}

/// `searchPackLoc`.
pub fn search_pack_loc(state: &mut State<'_>, target_id: &str, label: &str, pack_path: &str, reader: &PackReader, input: &Input<'_>) -> Status {
    let mut units: Vec<(usize, String)> = reader
        .index()
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name.ends_with(".loc"))
        .map(|(i, e)| (i, e.name.clone()))
        .collect();
    units.sort_by(|a, b| cmp_utf16(&a.1, &b.1));
    let mut status: Option<Status> = None;
    ordered(
        &units,
        |(entry, _)| scan_loc(reader, *entry, input),
        |(_, name), hits| {
            if state.is_canceled() {
                status = Some(Status::Canceled);
                return false;
            }
            let mut skip_entry: Option<usize> = None;
            for hit in hits {
                if skip_entry == Some(hit.entry) {
                    continue;
                }
                let result = SearchResult::Loc(LocResult {
                    pack_path: pack_path.to_string(),
                    pack_label: label.to_string(),
                    file_path: name.clone(),
                    key: to_string(&hit.key),
                    value: to_string(&hit.value),
                    matched_in: hit.matched_in,
                    match_start: hit.start as u32,
                    match_end: hit.end as u32,
                });
                match state.add_result(target_id, result) {
                    Outcome::StopTarget => {
                        status = Some(Status::Stopped);
                        return false;
                    }
                    // `break` leaves the key / value loop of this entry only
                    Outcome::StopFile => skip_entry = Some(hit.entry),
                    Outcome::Continue => {}
                }
            }
            true
        },
    );
    status.unwrap_or(if state.is_canceled() { Status::Canceled } else { Status::Complete })
}

// ---------------------------------------------------------------------------------------------------------------
// Text and rigid model files

enum FileOutcome {
    TooLarge,
    Unreadable,
    Canceled,
    Text(Scan<TextMatch>),
    Rigid(Scan<ByteMatch>),
}

fn scan_file(reader: &PackReader, entry: usize, is_rigid: bool, file_size: u32, input: &Input<'_>) -> FileOutcome {
    if f64::from(file_size) > input.max_file_bytes {
        return FileOutcome::TooLarge;
    }
    if input.cancelled() {
        return FileOutcome::Canceled;
    }
    let Ok(payload) = reader.read_payload(entry, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES) else { return FileOutcome::Unreadable };
    if is_rigid {
        FileOutcome::Rigid(scan_bytes(&payload, input.matcher, input.max_per_file, MAX_EXCERPT_LENGTH, input.chunk_bytes, input.overlap_bytes))
    } else {
        FileOutcome::Text(scan_packed_text(&payload, input.matcher, input.max_per_file))
    }
}

pub struct FileUnit {
    pub entry: usize,
    pub name: String,
    pub is_rigid: bool,
    pub file_size: u32,
}

/// The entries of a pack `searchPackFiles` would visit, in index order. `only` restricts to normalised names.
pub fn wanted_files(reader: &PackReader, wants_text: bool, wants_rigid: bool, only: Option<&std::collections::HashSet<String>>) -> Vec<FileUnit> {
    reader
        .index()
        .entries
        .iter()
        .enumerate()
        .filter_map(|(entry, e)| {
            let lower = normalize_name(&e.name);
            let rigid = is_rigid_path(&lower);
            if !((wants_text && is_text_path(&lower)) || (wants_rigid && rigid)) {
                return None;
            }
            if only.is_some_and(|names| !names.contains(&lower)) {
                return None;
            }
            Some(FileUnit { entry, name: e.name.clone(), is_rigid: rigid, file_size: e.file_size })
        })
        .collect()
}

/// `searchPackFiles` over already selected files.
pub fn search_pack_files(state: &mut State<'_>, target_id: &str, label: &str, pack_path: &str, reader: &PackReader, units: &[FileUnit], input: &Input<'_>) -> Status {
    let mut stopped = false;
    let mut canceled = false;
    ordered(
        units,
        |unit| scan_file(reader, unit.entry, unit.is_rigid, unit.file_size, input),
        |unit, outcome| {
            match outcome {
                FileOutcome::TooLarge => {
                    state.add_skipped(pack_path, &unit.name, SkipReason::TooLarge);
                    return true;
                }
                FileOutcome::Unreadable => {
                    state.add_skipped(pack_path, &unit.name, SkipReason::Unreadable);
                    return true;
                }
                FileOutcome::Canceled => {
                    canceled = true;
                    return false;
                }
                _ => {}
            }
            if state.is_canceled() {
                canceled = true;
                return false;
            }
            state.mark_file(target_id, pack_path, &unit.name);
            let results: Vec<SearchResult> = match outcome {
                FileOutcome::Rigid(scan) => {
                    if scan.truncated {
                        state.mark_truncated();
                    }
                    scan.matches
                        .into_iter()
                        .map(|m| {
                            SearchResult::RigidModel(RigidModelResult {
                                pack_path: pack_path.to_string(),
                                pack_label: label.to_string(),
                                file_path: unit.name.clone(),
                                offset: m.offset,
                                encoding: match m.encoding {
                                    ByteEncoding::Utf8 => RigidEncoding::Utf8,
                                    ByteEncoding::Utf16le => RigidEncoding::Utf16le,
                                },
                                excerpt: m.excerpt,
                                match_start_in_excerpt: m.match_start_in_excerpt,
                                match_end_in_excerpt: m.match_end_in_excerpt,
                            })
                        })
                        .collect()
                }
                FileOutcome::Text(scan) => {
                    if scan.truncated {
                        state.mark_truncated();
                    }
                    scan.matches
                        .into_iter()
                        .map(|m| {
                            SearchResult::Text(TextResult {
                                pack_path: pack_path.to_string(),
                                pack_label: label.to_string(),
                                file_path: unit.name.clone(),
                                line: m.line,
                                column: m.column,
                                offset: m.offset,
                                excerpt: m.excerpt,
                                match_start_in_excerpt: m.match_start_in_excerpt,
                                match_end_in_excerpt: m.match_end_in_excerpt,
                            })
                        })
                        .collect()
                }
                _ => unreachable!("handled above"),
            };
            for result in results {
                match state.add_result(target_id, result) {
                    Outcome::StopTarget => {
                        stopped = true;
                        return false;
                    }
                    Outcome::StopFile => break,
                    Outcome::Continue => {}
                }
            }
            !state.is_canceled()
        },
    );
    if canceled || state.is_canceled() {
        Status::Canceled
    } else if stopped {
        Status::Stopped
    } else {
        Status::Complete
    }
}

/// Encodes a label for the matcher tests; kept here so callers do not import `units`.
pub fn units_of(s: &str) -> Vec<u16> {
    encode(s)
}
