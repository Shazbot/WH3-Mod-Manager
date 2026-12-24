//! `asset_resolve_references` and `asset_find_references` of `references.ts`.
use std::collections::HashMap;

use rayon::prelude::*;

use whmm_core::json::{Json, JsonObject};

use super::localization::environment_inputs;
use super::{count, optional_text, page, report, text, Outcome};
use crate::context::Context;
use crate::error::{AutomationError, Code, Result};
use crate::object;
use crate::policy::{normalize_internal_pack_path, pack_file_path_key};
use crate::references::graph::{path_extension, Builder, Edge, Node, Options, Root};
use crate::references::rows::{table_logical_name, Session};
use crate::references::store::Store;
use crate::references::{is_ambiguous, prepare, winner_of, Candidate};
use crate::value::Value;

/// Diagnostics kept in a result.
const SHOWN: usize = 1000;
/// Assets read ahead of the walk at a time.
const READ_AHEAD: usize = 256;
/// Tables decoded ahead of the walk at a time.
const TABLES_AHEAD: usize = 32;

fn shown(diagnostics: &[Value]) -> Vec<Value> {
    diagnostics.iter().take(SHOWN).cloned().collect()
}

fn preview_page(items: Vec<Value>, offset: usize, limit: usize) -> Value {
    let mut value = Value::Obj(Vec::new());
    page(&mut value, items, offset, limit);
    value
}

fn node_values(nodes: &[Node]) -> Vec<Value> {
    nodes.iter().map(|node| node.value.clone()).collect()
}

fn edge_values<'a>(edges: impl IntoIterator<Item = &'a Edge>) -> Vec<Value> {
    edges.into_iter().map(|edge| edge.value.clone()).collect()
}

pub(super) fn resolve(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let environment = prepare(context, &environment_inputs(request))?;
    let mut roots = Vec::new();
    if let Some(Json::Arr(items)) = request.get("roots") {
        for item in items {
            roots.push(match item {
                Json::Str(path) => {
                    let normalized = normalize_internal_pack_path(path)?;
                    if table_logical_name(&normalized).is_some() {
                        return Err(AutomationError::with(
                            Code::InvalidArgument,
                            "DB row roots must include filePath and where filters",
                            object!("filePath" => normalized),
                        ));
                    }
                    Root::Asset(normalized)
                }
                Json::Obj(root) => Root::Db {
                    path: normalize_internal_pack_path(
                        root.get("filePath")
                            .and_then(Json::as_str)
                            .unwrap_or_default(),
                    )?,
                    filters: match root.get("where") {
                        Some(Json::Arr(filters)) => filters.clone(),
                        _ => Vec::new(),
                    },
                },
                _ => continue,
            });
        }
    }
    let store = Store::new(context, environment);
    let mut session = Session::new(&store);
    let options = Options::new(
        text(request, "traversal") == "recursive",
        count(request, "maxDepth"),
        count(request, "maxNodes"),
        count(request, "maxEdges"),
    );
    let graph = Builder::new(&mut session, options).build(&roots)?;
    let (offset, limit) = (count(request, "offset"), count(request, "limit"));
    let mut reported = None;
    if optional_text(request, "reportPath").is_some() {
        let full = object!(
            "roots" => Value::strings(&graph.roots),
            "nodes" => node_values(&graph.nodes),
            "edges" => edge_values(&graph.edges),
            "diagnostics" => graph.diagnostics.clone(),
            "complete" => graph.complete,
            "coverage" => graph.coverage.clone(),
        );
        reported = report(context, request, &store.env.source_paths, &full)?;
    }
    let mut data = object!(
        "roots" => Value::strings(&graph.roots),
        "complete" => graph.complete,
        "coverage" => graph.coverage.clone(),
        "nodePage" => preview_page(node_values(&graph.nodes), offset, limit),
        "edgePage" => preview_page(edge_values(&graph.edges), offset, limit),
        "diagnosticsTotal" => graph.diagnostics.len(),
        "diagnostics" => shown(&graph.diagnostics),
    );
    if let Some(path) = reported {
        data.set("reportPath", path);
    }
    Ok(Outcome {
        data,
        diagnostics: shown(&graph.diagnostics),
    })
}

fn load_mode_rank(mode: Option<&str>) -> u8 {
    match mode {
        Some("direct") => 0,
        Some("wsmodel") => 1,
        _ => 2,
    }
}

pub(super) fn find(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let environment = prepare(context, &environment_inputs(request))?;
    let target_path = normalize_internal_pack_path(text(request, "targetPath"))?;
    let store = Store::new(context, environment);
    let mut session = Session::new(&store);
    let options = Options::new(
        false,
        2,
        count(request, "maxNodes"),
        count(request, "maxEdges"),
    );
    let mut builder = Builder::new(&mut session, options);
    let (mut xml_files, mut dds_leaves, mut rigid_files, mut skipped) = (0, 0, 0, 0);
    let mut skipped_types: Vec<(String, usize)> = Vec::new();

    let assets: Vec<(&str, &[Candidate])> = store.env.assets.iter().collect();
    'assets: for chunk in assets.chunks(READ_AHEAD) {
        if !builder.at_capacity() {
            // Fills the caches the walk reads; a failure is reported by the walk.
            chunk.par_iter().for_each(|(key, candidates)| {
                let Some(winner) = winner_of(candidates) else {
                    return;
                };
                if context.cancel.is_cancelled() || is_ambiguous(candidates) {
                    return;
                }
                match path_extension(key).as_str() {
                    "variantmeshdefinition" | "wsmodel" | "xml.material" => {
                        let _ = store.extraction(winner);
                    }
                    "rigid_model_v2" => {
                        let _ = store.model(winner);
                    }
                    _ => {}
                }
            });
        }
        for &(_, candidates) in chunk {
            builder.session.check()?;
            if builder.at_capacity() {
                builder.note_capacity();
                break 'assets;
            }
            let Some(winner) = winner_of(candidates) else {
                continue;
            };
            let name = store.entry_name(winner);
            if is_ambiguous(candidates) {
                builder.session.complete = false;
                builder.session.warn(
                    "AMBIGUOUS_ASSET",
                    format!("Effective file path is ambiguous: {name}"),
                    Some(name),
                );
                continue;
            }
            let extension = path_extension(name);
            match extension.as_str() {
                "variantmeshdefinition" | "wsmodel" | "xml.material" => {
                    builder.add_asset_root(name, false)?;
                    xml_files += 1;
                    builder.drain()?;
                }
                "dds" => dds_leaves += 1,
                // Tables are scanned as rows below, after resolving the effective files.
                _ if table_logical_name(name).is_some() => {}
                "rigid_model_v2" => {
                    builder.add_asset_root(name, false)?;
                    rigid_files += 1;
                    builder.drain()?;
                }
                _ => {
                    skipped += 1;
                    let kind = match extension.is_empty() {
                        true => "(no extension)",
                        false => &extension,
                    };
                    match skipped_types.iter_mut().find(|(known, _)| known == kind) {
                        Some((_, count)) => *count += 1,
                        None => skipped_types.push((kind.to_string(), 1)),
                    }
                    builder.session.complete = false;
                    builder.session.warn(
                        "UNSUPPORTED_REVERSE_SCAN_TYPE",
                        format!("Reverse scanning skipped unsupported file type {kind}"),
                        Some(name),
                    );
                }
            }
        }
    }
    let target_key = pack_file_path_key(&target_path);
    let target_table = table_logical_name(&target_path);
    let tables: Vec<String> = store
        .env
        .db_files
        .iter()
        .map(|(table, _)| table.to_string())
        .collect();
    for (position, logical) in tables.iter().enumerate() {
        builder.session.check()?;
        if builder.at_capacity() {
            builder.note_capacity();
            break;
        }
        // Read a few ahead: the walk can stop long before the last one.
        if position % TABLES_AHEAD == 0 {
            let end = tables.len().min(position + TABLES_AHEAD);
            builder.session.prefetch(&tables[position..end]);
        }
        let table = builder.session.table(logical)?;
        for row in &table.rows {
            builder.session.check()?;
            if builder.at_capacity() {
                builder.note_capacity();
                break;
            }
            builder.add_row_root(row.clone());
            builder.drain()?;
        }
    }
    builder.drain()?;
    let mut graph = builder.finish();

    let unsupported_rigid = graph
        .nodes
        .iter()
        .filter(|n| n.extension == "rigid_model_v2" && n.coverage != "supportedRigidInternals")
        .count();
    if unsupported_rigid > 0 {
        match skipped_types
            .iter_mut()
            .find(|(k, _)| k == "rigid_model_v2")
        {
            Some((_, count)) => *count = unsupported_rigid,
            None => skipped_types.push(("rigid_model_v2".to_string(), unsupported_rigid)),
        }
        skipped += unsupported_rigid;
    }
    let nodes_by_id: HashMap<&str, &Node> =
        graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut matching: Vec<&Edge> = graph
        .edges
        .iter()
        .filter(|edge| {
            nodes_by_id.get(edge.target.as_str()).is_some_and(|target| {
                pack_file_path_key(&target.path) == target_key
                    || (target_table.is_some() && target.table == target_table)
            })
        })
        .collect();
    let rigid_target = graph
        .nodes
        .iter()
        .find(|n| n.table.is_none() && pack_file_path_key(&n.path) == target_key)
        .is_some_and(|n| n.extension == "rigid_model_v2");
    if rigid_target {
        matching.sort_by_key(|edge| load_mode_rank(edge.load_mode));
    }
    let of_mode = |edges: &mut dyn Iterator<Item = &Edge>, mode: &str| {
        edges.filter(|e| e.load_mode == Some(mode)).count()
    };
    let mut coverage = object!(
        "scanScope" => "effective XML-backed visual assets and DB rows plus supported RMV2 material textures; DDS files are fully covered leaves",
        "xmlFiles" => xml_files,
        "dbTables" => tables.len(),
        "ddsLeaves" => dds_leaves,
        "rigidFilesScanned" => rigid_files,
        "rigidFilesUnsupported" => unsupported_rigid,
        "directRigidBindings" => of_mode(&mut graph.edges.iter(), "direct"),
        "wsModelGeometryBindings" => of_mode(&mut graph.edges.iter(), "wsmodel"),
    );
    if rigid_target {
        coverage.set(
            "loaderCounts",
            object!(
                "direct" => of_mode(&mut matching.iter().copied(), "direct"),
                "wsmodel" => of_mode(&mut matching.iter().copied(), "wsmodel"),
            ),
        );
    }
    coverage.set(
        "embeddedTextureBindings",
        graph
            .edges
            .iter()
            .filter(|e| e.relationship == "embedded-texture")
            .count(),
    );
    coverage.set("skippedFiles", skipped);
    coverage.set(
        "unsupportedFileTypes",
        Value::Obj(
            skipped_types
                .into_iter()
                .map(|(kind, count)| (kind, count.into()))
                .collect(),
        ),
    );
    coverage.set("nodes", graph.nodes.len());
    coverage.set("edges", graph.edges.len());
    let references = edge_values(matching);
    let diagnostics = std::mem::take(&mut graph.diagnostics);

    let mut reported = None;
    if optional_text(request, "reportPath").is_some() {
        let full = object!(
            "targetPath" => &target_path,
            "complete" => graph.complete,
            "coverage" => coverage.clone(),
            "diagnostics" => diagnostics.clone(),
            "references" => references.clone(),
        );
        reported = report(context, request, &store.env.source_paths, &full)?;
    }
    let mut data = object!(
        "targetPath" => &target_path,
        "complete" => graph.complete,
        "coverage" => coverage,
        "references" => preview_page(references, count(request, "offset"), count(request, "limit")),
        "diagnosticsTotal" => diagnostics.len(),
        "diagnostics" => shown(&diagnostics),
    );
    if let Some(path) = reported {
        data.set("reportPath", path);
    }
    Ok(Outcome {
        data,
        diagnostics: shown(&diagnostics),
    })
}
