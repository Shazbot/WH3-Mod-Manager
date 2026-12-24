//! `runAffectedUnitAnalysis`: the units that use what changed, found through the visual references of the changed
//! assets and the evidence rows of the changed DB and loc rows.
mod sides;

use std::collections::{HashMap, HashSet};

use whmm_core::json::JsonObject;

use super::delta::{self, Delta, Matcher, AFTER, BEFORE};
use super::summary::{self, ChangedPath};
use super::{Packs, Record, Status};
use crate::context::Context;
use crate::error::Result;
use crate::object;
use crate::ops::{count, flag, optional_text, strings, Ordered};
use crate::policy::pack_file_path_key;
use crate::references::incoming::IncomingIndex;
use crate::references::rows::{diagnostic, js_text};
use crate::references::store::Store;
use crate::references::units::{visual_index, UnitRecord, VisualIndex};
use crate::references::{prepare, Inputs};
use crate::tables::parse_db_table_path;
use crate::value::Value;

use sides::*;

const SIDES: [&str; 2] = ["before", "after"];
const BYTE_METRIC: &str =
    "unique changed internal paths; each path uses max(before logical size, after logical size)";

pub(super) struct Affected {
    /// The result without `reportItems` and `sourcePaths`.
    pub data: Value,
    pub report_items: Vec<Value>,
    pub source_paths: Vec<String>,
    pub diagnostics: Vec<Value>,
}

/// What one side found about a unit.
pub(super) struct State {
    pub side: usize,
    pub paths: Vec<Value>,
    seen: HashSet<String>,
    /// Set from the unit's evidence.
    pub detail: Vec<(&'static str, Value)>,
}

pub(super) struct Unit {
    pub unit_key: String,
    pub land_unit_key: String,
    pub states: Vec<State>,
}

impl Unit {
    pub(super) fn value(&self) -> Value {
        let states: Vec<Value> = self
            .states
            .iter()
            .map(|state| {
                let mut value =
                    object!("state" => SIDES[state.side], "paths" => state.paths.clone());
                for (key, detail) in &state.detail {
                    value.set(key, detail.clone());
                }
                value
            })
            .collect();
        object!(
            "unitKey" => &self.unit_key,
            "landUnitKey" => &self.land_unit_key,
            "states" => states,
        )
    }
}

fn identity(unit: &str, land: &str) -> String {
    format!("{unit}\0{land}")
}

type Units = Ordered<Unit>;

fn add(units: &mut Units, unit_key: &str, land_unit_key: &str, side: usize, path: Value) {
    let unit = units.entry(&identity(unit_key, land_unit_key), || Unit {
        unit_key: unit_key.to_string(),
        land_unit_key: land_unit_key.to_string(),
        states: Vec::new(),
    });
    let at = match unit.states.iter().position(|state| state.side == side) {
        Some(at) => at,
        None => {
            unit.states.push(State {
                side,
                paths: Vec::new(),
                seen: HashSet::new(),
                detail: Vec::new(),
            });
            unit.states.len() - 1
        }
    };
    let state = &mut unit.states[at];
    if state.seen.insert(path.to_json()) {
        state.paths.push(path);
    }
}

fn text_of<'v>(value: &'v Value, key: &str) -> Option<&'v str> {
    match value.get(key) {
        Some(Value::Str(text)) => Some(text),
        _ => None,
    }
}

fn reason_of(delta: &Delta, side: usize) -> Value {
    let mut value = object!(
        "kind" => if delta.table.starts_with("loc:") { "localizationRow" } else { "databaseRow" },
        "table" => &delta.table,
        "rowStatus" => delta.status,
        "rowIdentity" => delta.identity.clone(),
        "changedFields" => Value::strings(&delta.changed_fields),
    );
    if let Some((file, _)) = &delta.files[side] {
        value.set("filePath", file);
    }
    value
}

/// Every unit of both sides with its evidence, matched against the row differences.
fn semantic_indexes(
    sides: &mut [Side; 2],
    deltas: &[Delta],
    units: &mut Units,
) -> Result<[VisualIndex; 2]> {
    let mut found = Vec::new();
    let mut indexes = Vec::with_capacity(2);
    for (number, side) in sides.iter_mut().enumerate() {
        let mut matcher = Matcher::new(deltas, number);
        let mut sink = |unit: &UnitRecord, evidence: &[Value]| matcher.unit(unit, evidence);
        indexes.push(visual_index(&mut side.session, None, Some(&mut sink))?);
        found.append(&mut matcher.found);
    }
    let [before, after]: [VisualIndex; 2] = match indexes.try_into() {
        Ok(indexes) => indexes,
        Err(_) => unreachable!("both sides were indexed"),
    };
    let indexes = [before, after];
    found.sort_unstable();
    for (delta, side, unit) in found {
        let unit = &indexes[side].units[unit];
        add(
            units,
            &unit.unit_key,
            &unit.land_unit_key,
            side,
            reason_of(&deltas[delta], side),
        );
    }
    Ok(indexes)
}

fn keys_for(units: &Units, side: usize) -> HashSet<String> {
    units
        .values()
        .filter(|unit| unit.states.iter().any(|state| state.side == side))
        .filter(|unit| !unit.unit_key.is_empty())
        .map(|unit| unit.unit_key.clone())
        .collect()
}

#[derive(Default)]
struct Metadata {
    incomplete: bool,
    diagnostics: Vec<Value>,
}

/// The evidence of the matched units, with its own completeness and diagnostics.
fn detail(side: &mut Side, keys: HashSet<String>, metadata: &mut Metadata) -> Result<VisualIndex> {
    if keys.is_empty() {
        return Ok(VisualIndex {
            roots: Vec::new(),
            units: Vec::new(),
            missing_tables: Vec::new(),
        });
    }
    let session = &mut side.session;
    let diagnostics = std::mem::take(&mut session.diagnostics);
    let complete = std::mem::replace(&mut session.complete, true);
    let mut sink = |_: &UnitRecord, _: &[Value]| {};
    let result = visual_index(session, Some(&keys), Some(&mut sink));
    let found = std::mem::replace(&mut session.diagnostics, diagnostics);
    let found_complete = std::mem::replace(&mut session.complete, complete);
    let result = result?;
    if !found_complete || !result.missing_tables.is_empty() {
        metadata.incomplete = true;
    }
    metadata.diagnostics.extend(found);
    Ok(result)
}

/// The visual matches of one side whose root the unit evidence does not list: unit identity, path key and root path.
fn unmatched_roots(
    units: &Units,
    side: usize,
    detail: &VisualIndex,
) -> Vec<(String, String, String)> {
    let signature = |unit: &str, land: &str, path: &str, kind: &str, reason: &str| {
        [unit, land, &pack_file_path_key(path), kind, reason].join("\0")
    };
    let roots: HashSet<String> = detail
        .roots
        .iter()
        .map(|r| {
            signature(
                &r.unit_key,
                &r.land_unit_key,
                &r.path,
                r.root_kind,
                &r.reason,
            )
        })
        .collect();
    let mut mismatches = Vec::new();
    for (key, unit) in units.iter() {
        for state in unit.states.iter().filter(|state| state.side == side) {
            for candidate in &state.paths {
                let (Some(root), Some(kind), Some(reason)) = (
                    text_of(candidate, "rootPath"),
                    text_of(candidate, "rootKind"),
                    text_of(candidate, "reason"),
                ) else {
                    continue;
                };
                if !roots.contains(&signature(
                    &unit.unit_key,
                    &unit.land_unit_key,
                    root,
                    kind,
                    reason,
                )) {
                    let path = text_of(candidate, "path").unwrap_or(root);
                    mismatches.push((key.to_string(), path.to_string(), root.to_string()));
                }
            }
        }
    }
    mismatches
}

fn is_asset(path: &str) -> bool {
    let lower = path.to_lowercase();
    [
        ".dds",
        ".variantmeshdefinition",
        ".wsmodel",
        ".rigid_model_v2",
        ".xml.material",
    ]
    .iter()
    .any(|extension| lower.ends_with(extension))
}

/// `path.extname(path).slice(1).toLowerCase()`.
fn extension(path: &str) -> String {
    let separator = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    let leaf = path.rsplit(separator).next().unwrap_or(path);
    match leaf.rfind('.') {
        Some(at) if at > 0 && leaf != ".." => leaf[at + 1..].to_lowercase(),
        _ => String::new(),
    }
}

fn changed_paths(packs: &Packs, records: &[Record]) -> Vec<ChangedPath> {
    let mut paths: Vec<ChangedPath> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for record in records.iter().filter(|r| r.status != Status::Identical) {
        let size = |side: &Option<super::Side>| side.as_ref().map_or(0, |s| s.logical_size);
        let before = record
            .before_entry(packs)
            .map(|e| (e.name.as_str(), size(&record.before)));
        let after = record
            .after_entry(packs)
            .map(|e| (e.name.as_str(), size(&record.after)));
        let from = record
            .from
            .as_deref()
            .map(|from| (from, size(&record.before)));
        let to =
            (record.status == Status::Moved).then(|| (record.name(packs), size(&record.after)));
        for (path, bytes) in [before, after, from, to].into_iter().flatten() {
            let key = pack_file_path_key(path);
            match at.get(&key) {
                Some(&at) => paths[at].bytes = paths[at].bytes.max(bytes),
                None => {
                    at.insert(key.clone(), paths.len());
                    paths.push(ChangedPath {
                        key,
                        path: path.to_string(),
                        bytes,
                        status: record.status.as_str(),
                    });
                }
            }
        }
    }
    paths
}

fn empty_graph(request: &JsonObject) -> Value {
    object!(
        "nodes" => 0,
        "edges" => 0,
        "maxDepth" => count(request, "affectedMaxDepth"),
        "maxNodes" => count(request, "affectedMaxNodes"),
        "maxEdges" => count(request, "affectedMaxEdges"),
        "hitLimit" => false,
        "scannedSources" => 0,
        "indexedEdges" => 0,
        "reversePathWalks" => 0,
    )
}

fn nothing_changed(request: &JsonObject) -> Affected {
    let graph = empty_graph(request);
    let side = object!("complete" => true, "graph" => graph, "roots" => 0);
    let empty = || Value::Arr(Vec::new());
    let data = object!(
        "complete" => true,
        "total" => 0,
        "offset" => count(request, "semanticOffset"),
        "limit" => count(request, "semanticLimit"),
        "nextOffset" => Value::Null,
        "hasMore" => false,
        "items" => empty(),
        "checklist" => object!(
            "units" => empty(),
            "campaignReviewAssets" => empty(),
            "byteMetric" => BYTE_METRIC,
        ),
        "changedPathCoverage" => empty(),
        "unresolvedPaths" => empty(),
        "limitReasons" => empty(),
        "analysis" => object!(
            "before" => side.clone(),
            "after" => side,
            "changedPaths" => 0,
            "unsupportedChangedFiles" => empty(),
            "diagnostics" => empty(),
        ),
    );
    Affected {
        data,
        report_items: Vec::new(),
        source_paths: Vec::new(),
        diagnostics: Vec::new(),
    }
}

/// The graph summary of one side.
fn side_value(request: &JsonObject, side: &Side) -> Value {
    let index = side.index.as_ref();
    let edges = index.map_or(0, IncomingIndex::edges);
    let hit_limit = side.root_limit
        || index.is_some_and(|index| {
            index.diagnostics.iter().any(|item| {
                matches!(
                    text_of(item, "code"),
                    Some("INCOMING_REFERENCE_SOURCE_LIMIT" | "INCOMING_REFERENCE_EDGE_LIMIT")
                )
            })
        })
        || side.traversal.as_ref().is_some_and(|t| {
            t.coverage.values().any(|c| {
                c.limit_reason
                    .as_deref()
                    .is_some_and(|reason| reason.starts_with("max"))
            })
        });
    let mut graph = empty_graph(request);
    graph.set("edges", edges);
    graph.set("nodes", side.roots.len());
    graph.set(
        "scannedSources",
        index.map_or(0, |index| index.scanned_sources),
    );
    graph.set("indexedEdges", edges);
    graph.set("reversePathWalks", side.walks());
    graph.set("hitLimit", hit_limit);
    object!(
        "complete" => side.index_complete() && !side.root_limit && side.session.complete,
        "graph" => graph,
        "roots" => side.total_roots,
    )
}

pub(super) fn run(
    context: &Context,
    request: &JsonObject,
    packs: &Packs,
    records: &[Record],
) -> Result<Affected> {
    if records.iter().all(|r| r.status == Status::Identical) {
        return Ok(nothing_changed(request));
    }
    let changed_pack = [physical(packs.before.path()), physical(packs.after.path())];
    let support: Vec<&str> = strings(request, "packPaths")
        .into_iter()
        .filter(|path| !changed_pack.contains(&physical(path)))
        .collect();
    let changed = changed_paths(packs, records);
    let (assets, keys): (Vec<String>, Vec<String>) = changed
        .iter()
        .filter(|item| is_asset(&item.path))
        .map(|item| (item.path.clone(), item.key.clone()))
        .unzip();
    let asset_keys: HashSet<&str> = keys.iter().map(String::as_str).collect();
    let is_table = |key: &str| key.ends_with(".loc") || parse_db_table_path(key).is_some();
    let unsupported: Vec<Value> = changed
        .iter()
        .filter(|item| !asset_keys.contains(item.key.as_str()) && !is_table(&item.key))
        .map(|item| {
            let extension = extension(&item.path);
            object!(
                "path" => &item.path,
                "status" => item.status,
                "extension" => if extension.is_empty() { "(none)".to_string() } else { extension },
            )
        })
        .collect();
    let max_roots = count(request, "affectedMaxRoots");
    let environment = |target: &str, reuse| {
        let mut mod_packs = support.clone();
        mod_packs.push(target);
        prepare(
            context,
            &Inputs {
                mod_packs,
                vanilla_packs: strings(request, "vanillaPackPaths"),
                game_data: optional_text(request, "gameDataPath"),
                with_vanilla: flag(request, "withVanilla"),
                visuals_only: true,
                reuse,
            },
        )
    };

    let mut progress = step(
        "roots",
        Some("before"),
        0,
        "Discovering before-state unit roots",
    );
    progress.paths = Some(changed.len() as u64);
    announce(context, progress);
    let mut before_store = Store::new(context, environment(packs.before.path(), None)?);
    // Both load orders scan the same packs for references.
    before_store.retain_scans = !assets.is_empty();
    let before = discover(&before_store, packs.before.path(), max_roots, "Before")?;
    let mut progress = step(
        "roots",
        Some("after"),
        1,
        "Discovering after-state unit roots",
    );
    progress.units = Some(before.roots.len() as u64);
    announce(context, progress);
    let after_environment = environment(packs.after.path(), Some(&before_store.env))?;
    let after_store = Store::sharing(after_environment, &before_store);
    let after = discover(&after_store, packs.after.path(), max_roots, "After")?;
    let mut sides = [before, after];

    let mut units = Units::new();
    reverse(
        request,
        &mut sides[BEFORE],
        BEFORE,
        &assets,
        &keys,
        &mut units,
    )?;
    let mut progress = step(
        "indexing",
        Some("after"),
        0,
        "Indexing after-state visual references",
    );
    progress.paths = Some(assets.len() as u64);
    announce(context, progress);
    reverse(
        request,
        &mut sides[AFTER],
        AFTER,
        &assets,
        &keys,
        &mut units,
    )?;

    let mut diagnostics = Vec::new();
    let deltas = delta::collect(context, packs, records, &mut diagnostics)?;
    let exhaustive = match deltas.is_empty() {
        true => None,
        false => Some(semantic_indexes(&mut sides, &deltas, &mut units)?),
    };
    let semantic_tables_complete = exhaustive
        .as_ref()
        .is_none_or(|indexes| indexes.iter().all(|i| i.missing_tables.is_empty()));

    let mut metadata = Metadata::default();
    let mut given = exhaustive
        .map(|indexes| indexes.map(Some))
        .unwrap_or_default();
    let mut details = Vec::with_capacity(2);
    for (number, side) in sides.iter_mut().enumerate() {
        let wanted = keys_for(&units, number);
        let message = format!("Loading {}-state evidence for matched units", SIDES[number]);
        let mut progress = step("hydration", Some(SIDES[number]), number as u64, &message);
        progress.units = Some(wanted.len() as u64);
        announce(context, progress);
        details.push(match given[number].take() {
            Some(index) => index,
            None => detail(side, wanted, &mut metadata)?,
        });
    }
    announce(
        context,
        step("hydration", None, 2, "Matched-unit evidence loaded"),
    );

    let mut unconfirmed = HashSet::new();
    for (number, detail) in details.iter().enumerate() {
        let mismatches = unmatched_roots(&units, number, detail);
        if mismatches.is_empty() {
            continue;
        }
        metadata.incomplete = true;
        for (_, path, _) in &mismatches {
            unconfirmed.insert(pack_file_path_key(path));
        }
        diagnostics.push(diagnostic(
            "AFFECTED_UNITS_VISUAL_EVIDENCE_MISSING",
            format!(
                "Source root evidence did not confirm {} visual match(es) in {}",
                mismatches.len(),
                SIDES[number]
            ),
            None,
        ));
        let mut rejected: Ordered<HashSet<String>> = Ordered::new();
        for (key, _, root) in mismatches {
            rejected.entry(&key, HashSet::new).insert(root);
        }
        for (key, roots) in rejected.iter() {
            let Some(unit) = units.get_mut(key) else {
                continue;
            };
            for state in unit.states.iter_mut().filter(|s| s.side == number) {
                state
                    .paths
                    .retain(|item| text_of(item, "rootPath").is_none_or(|r| !roots.contains(r)));
            }
            if !unit.states.iter().any(|state| !state.paths.is_empty()) {
                units.remove(key);
            }
        }
    }
    let by_identity: [HashMap<String, &UnitRecord>; 2] = [BEFORE, AFTER].map(|side| {
        details[side]
            .units
            .iter()
            .map(|u| (identity(&u.unit_key, &u.land_unit_key), u))
            .collect()
    });
    for (key, unit) in units.values_mut() {
        for state in &mut unit.states {
            let Some(found) = by_identity[state.side].get(key) else {
                metadata.incomplete = true;
                diagnostics.push(diagnostic(
                    "AFFECTED_UNITS_METADATA_MISSING",
                    format!(
                        "Source detail could not be confirmed for {}/{}",
                        unit.unit_key, unit.land_unit_key
                    ),
                    None,
                ));
                continue;
            };
            state.detail = vec![
                ("localizedName", found.localized_name.clone()),
                ("locKey", Value::from(&found.loc_key)),
                ("scopeSource", Value::from(found.scope_source)),
                ("unscoped", Value::from(found.unscoped)),
                ("factions", found.factions.clone()),
                (
                    "customBattlePermissionEvidence",
                    found.custom_battle_permissions.clone(),
                ),
            ];
        }
    }
    diagnostics.extend(metadata.diagnostics.iter().cloned());
    if !unsupported.is_empty() {
        diagnostics.push(diagnostic(
            "AFFECTED_UNITS_UNSUPPORTED_CHANGED_TYPES",
            "Some changed files are outside supported visual, DB, and LOC analysis",
            None,
        ));
    }

    // The units whose matches name a path, per side.
    let mut by_path: [HashMap<String, HashSet<&str>>; 2] = Default::default();
    let mut by_file: [HashMap<String, HashSet<&str>>; 2] = Default::default();
    for (key, unit) in units.iter() {
        context.cancel.check()?;
        for state in &unit.states {
            for item in &state.paths {
                if let Some(path) = text_of(item, "path") {
                    by_path[state.side]
                        .entry(pack_file_path_key(path))
                        .or_default()
                        .insert(key);
                }
                if let Some(path) = text_of(item, "filePath") {
                    by_file[state.side]
                        .entry(pack_file_path_key(path))
                        .or_default()
                        .insert(key);
                }
            }
        }
    }
    let semantic_complete = semantic_tables_complete
        && !diagnostics
            .iter()
            .any(|item| text_of(item, "code") == Some("AFFECTED_UNITS_TABLE_DELTA_UNAVAILABLE"));
    let mut limit_reasons: Vec<Value> = Vec::new();
    let mut coverage = Vec::with_capacity(changed.len());
    let mut unresolved = Vec::new();
    for item in &changed {
        let supported_asset = asset_keys.contains(item.key.as_str());
        let supported_table = is_table(&item.key);
        let mut states = Vec::with_capacity(2);
        let (mut matched, mut complete_both) = (false, true);
        for (number, side) in sides.iter().enumerate() {
            let count_in =
                |map: &HashMap<String, HashSet<&str>>| map.get(&item.key).map_or(0, HashSet::len);
            let (status, complete, found, walks, reason) = if !supported_asset {
                if !supported_table {
                    ("unsupported", false, 0, 0, None)
                } else {
                    let found = count_in(&by_file[number]);
                    let status = match (found, semantic_complete) {
                        (0, true) => "noMatch",
                        (0, false) => "incomplete",
                        _ => "matched",
                    };
                    let reason = (!semantic_complete)
                        .then(|| "semantic table coverage incomplete".to_string());
                    (status, semantic_complete, found, 0, reason)
                }
            } else {
                let traversed = side
                    .traversal
                    .as_ref()
                    .and_then(|t| t.coverage.get(&item.key));
                let state_complete = side.index_complete() && side.scan_complete;
                let complete = state_complete
                    && traversed.is_some_and(|c| c.complete)
                    && !unconfirmed.contains(&item.key);
                let found = count_in(&by_path[number]);
                let status = match (found, complete) {
                    (0, true) => "noMatch",
                    (0, false) => "incomplete",
                    _ => "matched",
                };
                let reason = (!complete).then(|| {
                    traversed
                        .and_then(|c| c.limit_reason.clone())
                        .unwrap_or_else(|| {
                            match state_complete {
                                true => "traversal incomplete",
                                false => "incoming index or roots incomplete",
                            }
                            .to_string()
                        })
                });
                let walks = traversed.map_or(0, |c| c.walks);
                (status, complete, found, walks, reason)
            };
            matched |= status == "matched";
            complete_both &= complete || status == "unsupported";
            let mut value = object!(
                "state" => SIDES[number],
                "status" => status,
                "complete" => complete,
                "units" => found,
                "walks" => walks,
            );
            if let Some(reason) = reason {
                let reason = Value::from(reason);
                if !limit_reasons.contains(&reason) {
                    limit_reasons.push(reason.clone());
                }
                value.set("limitReason", reason);
            }
            states.push(value);
        }
        let status = match (supported_asset || supported_table, matched, complete_both) {
            (false, _, _) => "unsupported",
            (_, true, _) => "matched",
            (_, _, true) => "noMatch",
            _ => "incomplete",
        };
        if status != "unsupported" && !complete_both {
            unresolved.push(Value::from(&item.path));
        }
        coverage.push(summary::Coverage {
            key: item.key.clone(),
            status,
            complete: complete_both,
            value: object!(
                "path" => &item.path,
                "bytes" => item.bytes,
                "status" => status,
                "complete" => complete_both,
                "states" => states,
            ),
        });
    }
    for side in &mut sides {
        if let Some(index) = &side.index {
            diagnostics.extend(index.diagnostics.iter().cloned());
        }
        if !side.index_complete() || side.root_limit || !side.coverage_complete() {
            side.session.complete = false;
        }
    }

    let mut items: Vec<&Unit> = units.values().collect();
    items.sort_by(|a, b| {
        whmm_core::collation::compare(&a.unit_key, &b.unit_key)
            .then_with(|| whmm_core::collation::compare(&a.land_unit_key, &b.land_unit_key))
    });
    let mut all: Ordered<Value> = Ordered::new();
    for item in diagnostics
        .iter()
        .chain(&sides[BEFORE].session.diagnostics)
        .chain(&sides[AFTER].session.diagnostics)
    {
        let part = |key: &str| item.get(key).map_or_else(String::new, js_text);
        let key = format!("{}\0{}\0{}", part("code"), part("path"), part("message"));
        *all.entry(&key, || Value::Null) = item.clone();
    }
    let complete = sides
        .iter()
        .all(|s| s.index_complete() && !s.root_limit && s.session.complete)
        && !metadata.incomplete
        && coverage.iter().all(|item| item.complete)
        && diagnostics.is_empty();
    let checklist = summary::checklist(
        context,
        &items,
        &changed,
        &keys,
        &coverage,
        &by_identity,
        !metadata.incomplete,
        metadata.diagnostics,
        BYTE_METRIC,
    )?;
    let (offset, limit) = (
        count(request, "semanticOffset"),
        count(request, "semanticLimit"),
    );
    let total = items.len();
    let end = offset.saturating_add(limit);
    let report_items: Vec<Value> = items.iter().map(|unit| unit.value()).collect();
    let page = report_items[offset.min(total)..end.min(total)].to_vec();
    let mut budgets = Value::Obj(Vec::new());
    for (name, key) in [
        ("maxDepth", "affectedMaxDepth"),
        ("maxNodes", "affectedMaxNodes"),
        ("maxEdges", "affectedMaxEdges"),
        ("maxRoots", "affectedMaxRoots"),
        ("maxScanSources", "affectedMaxScanSources"),
        ("maxIndexEdges", "affectedMaxIndexEdges"),
    ] {
        budgets.set(name, count(request, key));
    }
    let all: Vec<Value> = all.values().cloned().collect();
    let data = object!(
        "complete" => complete,
        "total" => total,
        "offset" => offset,
        "limit" => limit,
        "nextOffset" => if end < total { Value::from(end) } else { Value::Null },
        "hasMore" => end < total,
        "items" => page,
        "checklist" => checklist,
        "changedPathCoverage" => coverage.into_iter().map(|c| c.value).collect::<Vec<_>>(),
        "unresolvedPaths" => unresolved,
        "limitReasons" => limit_reasons,
        "analysis" => object!(
            "before" => side_value(request, &sides[BEFORE]),
            "after" => side_value(request, &sides[AFTER]),
            "changedPaths" => changed.len(),
            "unsupportedChangedFiles" => unsupported,
            "budgets" => budgets,
            "diagnostics" => all,
        ),
    );
    let mut source_paths: Vec<String> = Vec::new();
    for side in &sides {
        for path in &side.session.store.env.source_paths {
            if !source_paths.contains(path) {
                source_paths.push(path.clone());
            }
        }
    }
    Ok(Affected {
        diagnostics: affected_diagnostics(&data),
        data,
        report_items,
        source_paths,
    })
}

/// `affectedUnits.analysis.diagnostics`, which the operation's diagnostics repeat.
fn affected_diagnostics(data: &Value) -> Vec<Value> {
    match data.get("analysis").and_then(|a| a.get("diagnostics")) {
        Some(Value::Arr(items)) => items.clone(),
        _ => Vec::new(),
    }
}
