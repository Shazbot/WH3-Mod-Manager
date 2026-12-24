//! `unit_resolve` of `units.ts`.
use std::collections::{HashMap, HashSet};

use whmm_core::json::{Json, JsonObject};

use super::localization::{environment_inputs, finish};
use super::{count, flag, optional_text, report, strings, text, Outcome};
use crate::context::{Context, Progress};
use crate::error::{AutomationError, Result};
use crate::object;
use crate::policy::pack_file_path_key;
use crate::references::incoming::{self, dependency_extension, Limits};
use crate::references::localization::matches_lookup;
use crate::references::rows::{diagnostic, js_text, Session};
use crate::references::store::Store;
use crate::references::units::{normalize_root_path, preview, resolve_records, Query, Records};
use crate::references::visual_roots::{self, UnitRoot};
use crate::references::{prepare, resolve_asset, ProviderKind, Status};
use crate::value::Value;

const DEFAULT_DETAIL_LIMIT: usize = 100;

/// Keys once each, in the order they were added.
#[derive(Default)]
struct Ordered {
    list: Vec<String>,
    seen: HashSet<String>,
}

impl Ordered {
    fn add(&mut self, key: &str) {
        if self.seen.insert(key.to_string()) {
            self.list.push(key.to_string());
        }
    }
}

fn identity(unit: &str, land: &str) -> String {
    format!("{unit}\0{land}")
}

fn item_identity(item: &Value) -> String {
    let part = |key: &str| item.get(key).map_or_else(String::new, js_text);
    identity(&part("mainUnitKey"), &part("landUnitKey"))
}

fn progress(context: &Context, stage: &str, total: usize, paths: usize, message: &str) {
    if let Some(progress) = &context.progress {
        progress(&Progress {
            stage: stage.into(),
            completed: Some(0),
            total: Some(total as u64),
            paths: Some(paths as u64),
            message: Some(message.to_string()),
            ..Default::default()
        });
    }
}

struct MeshMatch {
    unit_key: String,
    land_unit_key: String,
    value: Value,
}

struct MeshQuery {
    complete: bool,
    identities: HashSet<String>,
    matches: Vec<MeshMatch>,
    coverage: Value,
}

impl MeshQuery {
    fn meshes(&self) -> Vec<Value> {
        self.matches.iter().map(|m| m.value.clone()).collect()
    }
}

pub(super) fn resolve(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let single = optional_text(request, "query");
    let many = match request.get("queries") {
        Some(Json::Arr(_)) => Some(strings(request, "queries")),
        _ => None,
    };
    if single.is_some_and(|query| !query.is_empty()) == many.is_some() {
        return Err(AutomationError::invalid(
            "unit resolve requires exactly one of query or queries",
        ));
    }
    let one = many.is_none();
    let queries: Vec<String> = many
        .unwrap_or_else(|| vec![single.unwrap_or_default()])
        .into_iter()
        .map(str::to_string)
        .collect();
    let search_by = text(request, "searchBy");
    let mut inputs = environment_inputs(request);
    inputs.visuals_only = search_by == "mesh";
    let store = Store::new(context, prepare(context, &inputs)?);
    let mut session = Session::new(&store);
    if search_by == "mesh" {
        return mesh(context, request, &store, &mut session, &queries, one);
    }
    let query = Query {
        queries: &queries,
        search_by,
        contains: text(request, "match") == "contains",
        case_sensitive: flag(request, "caseSensitive"),
    };
    let records = resolve_records(&mut session, Some(&query), None)?;
    let detail_limit = count(request, "detailLimit");
    let items_of = |index: usize| -> Vec<Value> {
        records.by_query[index]
            .iter()
            .map(|&at| records.items[at].clone())
            .collect()
    };
    let mut metadata = object!(
        "searchBy" => search_by,
        "missingTables" => Value::strings(&records.missing_tables),
        "coverage" => records.coverage.clone(),
    );
    if one {
        metadata.set("query", &queries[0]);
        return finish(context, request, &session, items_of(0), metadata, |item| {
            preview(item, detail_limit)
        });
    }
    let (offset, limit) = (count(request, "offset"), count(request, "limit"));
    let result = |index: usize, paged: bool| {
        let items = items_of(index);
        let total = items.len();
        let start = offset.min(total);
        let end = offset.saturating_add(limit).min(total);
        let has_more = offset.saturating_add(end - start) < total;
        let shown: Vec<Value> = match paged {
            true => items[start..end]
                .iter()
                .map(|item| preview(item, detail_limit))
                .collect(),
            false => items,
        };
        object!(
            "query" => &queries[index],
            "searchBy" => search_by,
            "complete" => session.complete,
            "total" => total,
            "offset" => offset,
            "limit" => limit,
            "hasMore" => has_more,
            "nextOffset" => match has_more {
                true => Value::from(offset + (end - start)),
                false => Value::Null,
            },
            "items" => shown,
        )
    };
    let results = |paged: bool| {
        (0..queries.len())
            .map(|index| result(index, paged))
            .collect::<Vec<_>>()
    };
    let full = |paged: bool| {
        let mut value = metadata.clone();
        value.set("queries", Value::strings(&queries));
        value.set("results", results(paged));
        value.set("complete", session.complete);
        value.set("diagnostics", session.diagnostics.clone());
        value
    };
    let mut reported = None;
    if optional_text(request, "reportPath").is_some() {
        reported = report(context, request, &store.env.source_paths, &full(false))?;
    }
    let mut data = full(true);
    if let Some(path) = reported {
        data.set("reportPath", path);
    }
    Ok(Outcome {
        data,
        diagnostics: session.diagnostics.clone(),
    })
}

/// Mesh queries can name a variant mesh definition, WS model or rigid model: the matching asset paths are walked back
/// to the unit visual roots that reach them.
fn mesh(
    context: &Context,
    request: &JsonObject,
    store: &Store,
    session: &mut Session,
    queries: &[String],
    one: bool,
) -> Result<Outcome> {
    let search_by = "mesh";
    let match_mode = text(request, "match");
    let contains = match_mode == "contains";
    let case_sensitive = flag(request, "caseSensitive");
    let max_roots = count(request, "maxRoots");
    let max_nodes = count(request, "maxNodes");
    progress(
        context,
        "roots",
        queries.len(),
        queries.len(),
        "Discovering unit visual roots",
    );
    let scan = visual_roots::collect(session, None)?;
    let target_pack = strings(request, "packPaths").last().copied();
    let mut ranked: Vec<(u8, UnitRoot)> = Vec::new();
    for root in scan.roots {
        session.check()?;
        let rank = match resolve_asset(&store.env, &root.path, false)?.winner() {
            Some(winner) if Some(store.pack_path(winner)) == target_pack => 0,
            Some(winner) if store.provider(winner).kind == ProviderKind::Mod => 1,
            Some(_) => 2,
            None => 3,
        };
        ranked.push((rank, root));
    }
    ranked.sort_by_key(|(rank, _)| *rank);
    let root_limit = ranked.len() > max_roots;
    ranked.truncate(max_roots);
    let selected: Vec<UnitRoot> = ranked.into_iter().map(|(_, root)| root).collect();

    let normalized: Vec<String> = queries.iter().map(|q| normalize_root_path(q)).collect();
    let mut targets: Vec<Ordered> = queries.iter().map(|_| Ordered::default()).collect();
    let mut order = Ordered::default();
    let mut paths: HashMap<String, String> = HashMap::new();
    for (key, candidates) in store.env.assets.iter() {
        session.check()?;
        if dependency_extension(key).is_none() {
            continue;
        }
        let normalized_path = normalize_root_path(key);
        for (index, query) in normalized.iter().enumerate() {
            if matches_lookup(&normalized_path, query, contains, case_sensitive) {
                let entry = candidates
                    .last()
                    .map_or_else(|| key.to_string(), |&c| store.entry_name(c).to_string());
                let target = pack_file_path_key(key);
                targets[index].add(&target);
                order.add(&target);
                paths.insert(target, entry);
            }
        }
    }
    for (index, query) in queries.iter().enumerate() {
        if match_mode != "exact" {
            continue;
        }
        let resolution = resolve_asset(&store.env, query, true)?;
        if resolution.status == Status::Found {
            let key = pack_file_path_key(&resolution.key);
            targets[index].add(&key);
            order.add(&key);
            paths.insert(key, resolution.path);
        }
    }
    let mut target_keys = order.list;
    let candidate_limit = target_keys.len() > max_nodes;
    if candidate_limit {
        target_keys.truncate(max_nodes);
        let allowed: HashSet<&String> = target_keys.iter().collect();
        for keys in &mut targets {
            keys.list.retain(|key| allowed.contains(key));
        }
    }
    let effective: Vec<String> = target_keys.iter().map(|key| paths[key].clone()).collect();
    let index_targets: &[String] = match selected.is_empty() {
        true => &[],
        false => &effective,
    };
    let index = incoming::create(
        session,
        index_targets,
        count(request, "maxScanSources"),
        count(request, "maxIndexEdges"),
    )?;
    progress(
        context,
        "traversal",
        queries.len(),
        effective.len(),
        "Walking incoming visual references",
    );
    let traversal = index.find_many(
        session,
        &effective,
        &selected,
        &Limits {
            max_depth: count(request, "maxDepth"),
            max_nodes,
            max_edges: count(request, "maxEdges"),
            max_work_nodes: None,
            max_work_edges: None,
        },
    )?;

    let mut matched: Vec<Vec<MeshMatch>> = Vec::new();
    for keys in &targets {
        let mut matches: Vec<MeshMatch> = Vec::new();
        let mut positions: HashMap<String, usize> = HashMap::new();
        for key in &keys.list {
            session.check()?;
            let path = paths.get(key);
            for found in traversal.matches.get(key).map_or(&[][..], Vec::as_slice) {
                let root = &selected[found.root];
                let chain = Value::Arr(found.chain.clone());
                let signature = Value::Arr(vec![
                    Value::from(&root.unit_key),
                    Value::from(&root.land_unit_key),
                    Value::from(&root.path),
                    path.map_or(Value::Null, Value::from),
                    chain.clone(),
                ])
                .to_json();
                let entry = MeshMatch {
                    unit_key: root.unit_key.clone(),
                    land_unit_key: root.land_unit_key.clone(),
                    value: object!(
                        "unitKey" => &root.unit_key,
                        "landUnitKey" => &root.land_unit_key,
                        "rootPath" => &root.path,
                        "rootKind" => root.root_kind,
                        "queryPath" => path.unwrap_or(key),
                        "reason" => &root.reason,
                        "chain" => chain,
                    ),
                };
                match positions.get(&signature) {
                    Some(&at) => matches[at] = entry,
                    None => {
                        positions.insert(signature, matches.len());
                        matches.push(entry);
                    }
                }
            }
        }
        matched.push(matches);
    }
    let matched_keys: HashSet<String> = matched
        .iter()
        .flatten()
        .map(|m| m.unit_key.clone())
        .filter(|key| !key.is_empty())
        .collect();
    let records = match matched_keys.is_empty() {
        true => Records {
            items: Vec::new(),
            by_query: Vec::new(),
            missing_tables: Vec::new(),
            coverage: object!(
                "tables" => Value::Obj(Vec::new()),
                "campaignRecruitment" => "",
                "optimization" => "",
                "characterVisuals" => "",
            ),
        },
        false => resolve_records(session, None, Some(&matched_keys))?,
    };
    // The records are resolved without the request, so lists are cut at the default limit, not at its `detailLimit`.
    let detail_limit = DEFAULT_DETAIL_LIMIT;
    if root_limit {
        session.diagnostics.push(diagnostic(
            "UNIT_MESH_ROOT_LIMIT",
            format!("Unit mesh lookup reached maxRoots ({max_roots})"),
            None,
        ));
    }
    if candidate_limit {
        session.diagnostics.push(diagnostic(
            "UNIT_MESH_TARGET_LIMIT",
            format!(
                "Unit mesh lookup reached maxNodes ({max_nodes}) while selecting matching asset paths"
            ),
            None,
        ));
    }
    session.diagnostics.extend_from_slice(&index.diagnostics);

    let mesh_queries: Vec<MeshQuery> = matched
        .into_iter()
        .zip(&targets)
        .map(|(matches, keys)| {
            let coverage: Vec<_> = keys
                .list
                .iter()
                .map(|key| traversal.coverage.get(key))
                .collect();
            let complete = session.complete
                && !root_limit
                && !candidate_limit
                && index.complete
                && coverage.iter().all(|c| c.is_some_and(|c| c.complete));
            let unresolved: Vec<&String> = keys
                .list
                .iter()
                .filter(|key| !traversal.coverage.get(*key).is_some_and(|c| c.complete))
                .collect();
            MeshQuery {
                complete,
                identities: matches
                    .iter()
                    .map(|m| identity(&m.unit_key, &m.land_unit_key))
                    .collect(),
                coverage: object!(
                    "candidatePaths" => keys.list.len(),
                    "matchedRoots" => matches.len(),
                    "reversePathWalks" => coverage.iter().map(|c| c.map_or(0, |c| c.walks)).sum::<usize>(),
                    "maxScanSources" => count(request, "maxScanSources"),
                    "maxIndexEdges" => count(request, "maxIndexEdges"),
                    "maxRoots" => max_roots,
                    "unresolvedPaths" => Value::strings(unresolved),
                ),
                matches,
            }
        })
        .collect();
    if root_limit
        || candidate_limit
        || !index.complete
        || mesh_queries.iter().any(|query| !query.complete)
    {
        session.complete = false;
    }
    let items_of = |query: &MeshQuery| -> Vec<Value> {
        records
            .items
            .iter()
            .filter(|item| query.identities.contains(&item_identity(item)))
            .cloned()
            .collect()
    };
    let missing = Value::strings(&records.missing_tables);
    if let (true, Some(query)) = (one, mesh_queries.first()) {
        let metadata = object!(
            "query" => &queries[0],
            "searchBy" => search_by,
            "missingTables" => missing,
            "coverage" => records.coverage.clone(),
            "meshCoverage" => query.coverage.clone(),
            "matchedMeshes" => query.meshes(),
        );
        return finish(
            context,
            request,
            session,
            items_of(query),
            metadata,
            |item| preview(item, detail_limit),
        );
    }
    let (offset, limit) = (count(request, "offset"), count(request, "limit"));
    let results = |paged: bool| -> Vec<Value> {
        mesh_queries
            .iter()
            .zip(queries)
            .map(|(query, name)| {
                let items = items_of(query);
                let total = items.len();
                let start = offset.min(total);
                let end = offset.saturating_add(limit);
                let shown: Vec<Value> = match paged {
                    true => items[start..end.min(total)]
                        .iter()
                        .map(|item| preview(item, detail_limit))
                        .collect(),
                    false => items,
                };
                object!(
                    "query" => name,
                    "searchBy" => search_by,
                    "match" => match_mode,
                    "complete" => query.complete,
                    "total" => total,
                    "offset" => offset,
                    "limit" => limit,
                    "nextOffset" => match end < total {
                        true => Value::from(end),
                        false => Value::Null,
                    },
                    "hasMore" => end < total,
                    "items" => shown,
                    "matchedMeshes" => query.meshes(),
                    "coverage" => query.coverage.clone(),
                )
            })
            .collect()
    };
    let complete = session.complete && mesh_queries.iter().all(|query| query.complete);
    let full = |paged: bool| {
        object!(
            "searchBy" => search_by,
            "queries" => Value::strings(queries),
            "results" => results(paged),
            "complete" => complete,
            "missingTables" => missing.clone(),
            "coverage" => records.coverage.clone(),
            "diagnostics" => session.diagnostics.clone(),
        )
    };
    let mut reported = None;
    if optional_text(request, "reportPath").is_some() {
        reported = report(context, request, &store.env.source_paths, &full(false))?;
    }
    let mut data = full(true);
    if let Some(path) = reported {
        data.set("reportPath", path);
    }
    Ok(Outcome {
        data,
        diagnostics: session.diagnostics.clone(),
    })
}
