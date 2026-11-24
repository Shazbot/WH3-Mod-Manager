//! The base game sources: the vanilla DB cache (the retired `vanillaDbCache/search.ts`), the loc cache and the pack file index.
use std::collections::{HashMap, HashSet};

use whmm_core::pack::{PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::search_text::{is_text_path, normalize_name};
use whmm_core::vanilla_pack_index::query::files_matching;
use whmm_core::vanilla_pack_index::units_to_string;

use crate::matcher::Matcher;
use crate::model::*;
use crate::pack::{pack_label_from_path, search_pack_files, wanted_files, Input};
use crate::state::{Outcome, State, Status};
use crate::tables::parse_db_table_path;
use crate::units::{encode, to_string};

/// `searchVanillaDbTarget`.
pub fn search_vanilla_db(state: &mut State<'_>, matcher: &Matcher, target_id: &str) -> Result<Status, String> {
    let Some(reader) = state.input.vanilla_db.clone() else {
        state.add_warning("Base game DB cache unavailable.");
        return Ok(Status::Complete);
    };
    let report = state.report;
    let found = match reader.search_pool(|value| matcher.test_str(value), state.input.max_results_per_target, || report.cancelled()) {
        Ok(found) => found,
        // an unreadable cache is a miss, like the store wrapper's integrity handling
        Err(message) => {
            log::warn!("vanilla DB search: {}", message.message());
            state.add_warning("Base game DB cache unavailable.");
            return Ok(Status::Complete);
        }
    };
    if found.truncated {
        state.mark_truncated();
    }
    if found.canceled || state.is_canceled() {
        return Ok(Status::Canceled);
    }
    let pack_label = pack_label_from_path(&found.db_pack_path);
    for m in found.matches {
        if state.is_canceled() {
            return Ok(Status::Canceled);
        }
        let Some(parsed) = parse_db_table_path(&m.packed_file_path) else { continue };
        state.mark_file(target_id, &found.db_pack_path, &m.packed_file_path);
        let value = encode(&m.value);
        if !matcher.test(&value) {
            continue;
        }
        let Some((start, end)) = matcher.find(&value, 0) else { continue };
        let result = SearchResult::Db(DbResult {
            pack_path: found.db_pack_path.clone(),
            pack_label: pack_label.clone(),
            packed_file_path: m.packed_file_path.clone(),
            db_name: parsed.name.to_string(),
            db_subname: parsed.subname.to_string(),
            db_folder: parsed.folder.to_string(),
            column_name: m.column_name,
            row_index: m.row_index,
            value: m.value,
            match_start: start as u32,
            match_end: end as u32,
        });
        if state.add_result(target_id, result) == Outcome::StopTarget {
            return Ok(Status::Stopped);
        }
    }
    state.add_warning("base game DB: text columns only");
    Ok(Status::Complete)
}

struct Source {
    pack_path: String,
    file_path: String,
    pack_label: String,
}

/// `sourceFromLabel`: `<pack path>\0<file path>`, or the first vanilla pack and the bare label.
fn source_from_label(label: Option<&str>, fallback: Option<&str>) -> Option<Source> {
    if let Some(label) = label.filter(|l| !l.is_empty()) {
        if let Some(separator) = label.find('\0').filter(|&s| s > 0) {
            let pack_path = &label[..separator];
            return Some(Source {
                pack_path: pack_path.to_string(),
                file_path: label[separator + 1..].to_string(),
                pack_label: pack_label_from_path(pack_path),
            });
        }
    }
    let pack_path = fallback?;
    Some(Source { pack_path: pack_path.to_string(), file_path: label.unwrap_or("").to_string(), pack_label: pack_label_from_path(pack_path) })
}

/// `searchVanillaLocTarget`.
pub fn search_vanilla_loc(state: &mut State<'_>, matcher: &Matcher, target_id: &str) -> Result<Status, String> {
    let Some(reader) = state.input.vanilla_loc.clone() else {
        state.add_warning("Base game localisation cache unavailable.");
        return Ok(Status::Complete);
    };
    let fallback = state.input.vanilla_pack_paths.first().cloned();
    let search_in = state.input.loc_search_in;
    let mut stopped: Option<Status> = None;
    reader.for_each_entry(1024 * 1024, |key, value, _rank, label, _row| {
        if state.is_canceled() {
            stopped = Some(Status::Canceled);
            return false;
        }
        let searched_keys = matches!(search_in, LocSearchIn::Keys | LocSearchIn::Both);
        let searched_values = matches!(search_in, LocSearchIn::Values | LocSearchIn::Both);
        // cheap rejection before the provenance is resolved
        let key_hit = searched_keys && matcher.test(key);
        let value_hit = searched_values && matcher.test_str(value);
        let Some(source) = source_from_label(label, fallback.as_deref()) else {
            state.add_warning("Base game loc result provenance unavailable.");
            return true;
        };
        for (matched_in, hit) in [(MatchedIn::Key, key_hit), (MatchedIn::Value, value_hit)] {
            if !hit {
                continue;
            }
            let found = match matched_in {
                MatchedIn::Key => matcher.find(key, 0),
                MatchedIn::Value => {
                    let value_units = encode(value);
                    matcher.find(&value_units, 0)
                }
            };
            let Some((start, end)) = found else { continue };
            state.mark_file(target_id, &source.pack_path, &source.file_path);
            let result = SearchResult::Loc(LocResult {
                pack_path: source.pack_path.clone(),
                pack_label: source.pack_label.clone(),
                file_path: source.file_path.clone(),
                key: to_string(key),
                value: value.to_string(),
                matched_in,
                match_start: start as u32,
                match_end: end as u32,
            });
            if state.add_result(target_id, result) == Outcome::StopTarget {
                stopped = Some(Status::Stopped);
                return false;
            }
        }
        true
    })?;
    state.add_warning("base game loc: localisation packs only");
    Ok(stopped.unwrap_or(if state.is_canceled() { Status::Canceled } else { Status::Complete }))
}

/// `searchVanillaFilesTarget`.
pub fn search_vanilla_files(state: &mut State<'_>, target: &SearchTarget, target_id: &str, input: &Input<'_>) -> Result<Status, String> {
    let Some(index) = state.input.vanilla_index.clone() else {
        state.add_warning("Base game pack file index unavailable.");
        return Ok(Status::Complete);
    };
    let wants_text = target.wants(ResultKind::Text);
    let wants_rigid = target.wants(ResultKind::RigidModel);
    let winning = files_matching(&index, |units| {
        let path = units_to_string(units);
        (wants_text && is_text_path(&path)) || (wants_rigid && path.ends_with(".rigid_model_v2"))
    });
    // Grouped by lower cased pack name, in the order of the pack's first winning file.
    let mut order: Vec<String> = Vec::new();
    let mut by_pack: HashMap<String, HashSet<String>> = HashMap::new();
    for (path, pack_name) in winning {
        let key = pack_name.to_lowercase();
        let set = by_pack.entry(key.clone()).or_insert_with(|| {
            order.push(key.clone());
            HashSet::new()
        });
        set.insert(units_to_string(&path));
    }
    let pack_paths = state.input.vanilla_pack_paths.clone();
    for pack_name in order {
        if state.is_canceled() {
            return Ok(Status::Canceled);
        }
        let Some(pack_path) = pack_paths.iter().find(|p| pack_label_from_path(p).to_lowercase() == pack_name) else { continue };
        let label = pack_label_from_path(pack_path);
        let reader = match PackReader::open(pack_path, state.input.game, DEFAULT_MAX_INDEX_BYTES) {
            Ok(reader) => reader,
            Err(e) => {
                state.add_warning(format!("{label}: could not read pack ({}).", e.0));
                if state.is_canceled() {
                    return Ok(Status::Canceled);
                }
                continue;
            }
        };
        let names = &by_pack[&pack_name];
        let units = wanted_files(&reader, wants_text, wants_rigid, Some(names));
        let status = search_pack_files(state, target_id, &label, pack_path, &reader, &units, input);
        if status != Status::Complete {
            return Ok(status);
        }
    }
    Ok(if state.is_canceled() { Status::Canceled } else { Status::Complete })
}

/// Normalised key of a stored name, as the index holds it.
pub fn index_key(name: &str) -> String {
    normalize_name(name)
}
