//! `pack_validate` of `operations.ts`: path, payload and model checks of one pack in a load order, and with a baseline
//! the diagnostics it adds and resolves.
use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use whmm_core::json::JsonObject;
use whmm_core::rmv2::{parse_rmv2, Model, ParseOptions};

use super::{count, flag, optional_text, page, report, strings, text, Outcome};
use crate::context::Context;
use crate::error::{Code, Result};
use crate::object;
use crate::pack_access::{open_pack, Pack};
use crate::policy::{normalize_internal_pack_path, pack_file_path_key};
use crate::references::graph::{path_extension, Builder, Options};
use crate::references::materials::inspect_wsmodel;
use crate::references::rows::{diagnostic, diagnostic_with, Session};
use crate::references::store::{decode_text, is_fatal, Store};
use crate::references::{
    is_ambiguous, prepare, resolve_asset, winner_of, Environment, Inputs, Status,
};
use crate::tables::{load_packed_table, parse_db_table_path};
use crate::value::Value;

/// Entries read and checked together.
const CHUNK: usize = 64;

struct Params<'r> {
    pack_path: &'r str,
    vanilla: Vec<String>,
    mods: Vec<String>,
    game_data: Option<&'r str>,
    with_vanilla: bool,
    full_payloads: bool,
}

struct Checked {
    data: Value,
    diagnostics: Vec<Value>,
    environment: Environment,
    baseline: Option<String>,
    /// The supporting packs the request named, without the target and the baseline.
    vanilla: Vec<String>,
    mods: Vec<String>,
}

/// What one entry adds.
#[derive(Default)]
struct Found {
    diagnostics: Vec<Value>,
    model: Option<Model>,
    models: usize,
    unsupported_parts: usize,
    unresolved_textures: usize,
}

fn canonical(path: &str) -> String {
    let resolved = crate::policy::resolve(path);
    match cfg!(windows) {
        true => resolved.to_lowercase(),
        false => resolved,
    }
}

fn is_table(name: &str) -> bool {
    normalize_internal_pack_path(name)
        .is_ok_and(|path| parse_db_table_path(&path.to_lowercase()).is_some())
}

fn check_entry(
    context: &Context,
    params: &Params,
    pack: &Pack,
    store: &Store,
    position: usize,
) -> Result<Found> {
    let mut found = Found::default();
    let name = &pack.entry(position).name;
    let lower = name.to_lowercase();
    let is_model = lower.ends_with(".rigid_model_v2");
    if !params.full_payloads && !lower.ends_with(".loc") && !is_table(name) && !is_model {
        return Ok(found);
    }
    let result = payload_checks(context, pack, store, position, &lower, is_model, &mut found);
    if let Err(error) = result {
        if is_fatal(&error) {
            return Err(error);
        }
        let unsupported = error.code == Code::Unsupported;
        found.diagnostics.push(diagnostic_with(
            match unsupported {
                true => "UNSUPPORTED_PAYLOAD",
                false => "INVALID_PAYLOAD",
            },
            error.message,
            match unsupported {
                true => "warning",
                false => "error",
            },
            Some(name),
        ));
    }
    Ok(found)
}

fn payload_checks(
    context: &Context,
    pack: &Pack,
    store: &Store,
    position: usize,
    lower: &str,
    is_model: bool,
    found: &mut Found,
) -> Result<()> {
    let name = &pack.entry(position).name;
    pack.check_unchanged("Pack changed since its index was read")?;
    let bytes = pack.read_payload(context, position)?;
    pack.check_unchanged("Pack changed since its index was read")?;
    if is_model {
        found.models += 1;
        let model = match parse_rmv2(&bytes, ParseOptions::default()) {
            Ok(model) => model,
            Err(error) => {
                found.diagnostics.push(match error.unsupported {
                    true => diagnostic("UNSUPPORTED_RMV2_MODEL", error.message, Some(name)),
                    false => {
                        diagnostic_with("INVALID_RMV2_MODEL", error.message, "error", Some(name))
                    }
                });
                return Ok(());
            }
        };
        for lod in &model.lods {
            context.cancel.check()?;
            for part in &lod.parts {
                let textures = match (&part.unsupported_reason, &part.textures) {
                    (None, Some(textures)) => textures,
                    (reason, _) => {
                        found.unsupported_parts += 1;
                        found.diagnostics.push(diagnostic(
                            "UNSUPPORTED_RMV2_PART",
                            format!(
                                "LOD {} part {}: {}",
                                lod.lod_index,
                                part.part_index,
                                reason.as_deref().unwrap_or("unsupported layout")
                            ),
                            Some(name),
                        ));
                        continue;
                    }
                };
                if part.non_finite_uvs > 0 {
                    found.diagnostics.push(diagnostic(
                        "NON_FINITE_RMV2_UV",
                        format!(
                            "LOD {} part {}: {} vertex UVs are not finite",
                            lod.lod_index, part.part_index, part.non_finite_uvs
                        ),
                        Some(name),
                    ));
                }
                for (slot, texture) in textures.iter().enumerate() {
                    if texture.path.trim().is_empty() {
                        continue;
                    }
                    let status = match resolve_asset(&store.env, &texture.path, false) {
                        Ok(resolved) => resolved.status,
                        Err(error) if is_fatal(&error) => return Err(error),
                        Err(_) => {
                            found.unresolved_textures += 1;
                            found.diagnostics.push(diagnostic(
                                "INVALID_RMV2_TEXTURE_PATH",
                                format!(
                                    "invalid embedded texture path at LOD {} part {} slot {slot}: {}",
                                    lod.lod_index, part.part_index, texture.path
                                ),
                                Some(name),
                            ));
                            continue;
                        }
                    };
                    let (code, status) = match status {
                        Status::Found => continue,
                        Status::Missing => ("MISSING_RMV2_TEXTURE", "missing"),
                        Status::Ambiguous => ("AMBIGUOUS_RMV2_TEXTURE", "ambiguous"),
                    };
                    found.unresolved_textures += 1;
                    found.diagnostics.push(diagnostic(
                        code,
                        format!(
                            "{status} embedded texture at LOD {} part {} slot {slot}: {}",
                            lod.lod_index, part.part_index, texture.path
                        ),
                        Some(name),
                    ));
                }
            }
        }
        found.model = Some(model);
        return Ok(());
    }
    if super::write::is_xml(lower) {
        if let Some(details) = super::write::xml_error(&bytes) {
            found.diagnostics.push(diagnostic_with(
                "INVALID_XML",
                details.to_json(),
                "error",
                Some(name),
            ));
        }
    }
    if lower.ends_with(".loc") || is_table(name) {
        match load_packed_table(name, &bytes) {
            Ok(_) => {}
            Err(error) if error.code == Code::Unsupported => found.diagnostics.push(diagnostic(
                "UNSUPPORTED_TABLE_SCHEMA",
                error.message,
                Some(name),
            )),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// One loader edge of a model: the asset that names it and how.
struct Loader {
    target: String,
    source: String,
    mode: &'static str,
}

/// `findRigidLoaderEdges`.
fn loader_edges(store: &Store, targets: &HashSet<&str>) -> Result<(Vec<Loader>, bool, Vec<Value>)> {
    let mut session = Session::new(store);
    let mut options = Options::new(false, 32, 25_000, 50_000);
    options.rigid_internals = false;
    options.wsmodel_materials = false;
    let mut builder = Builder::new(&mut session, options);
    for (_, candidates) in store.env.assets.iter() {
        builder.session.check()?;
        if builder.at_capacity() {
            builder.note_capacity();
            break;
        }
        let Some(winner) = winner_of(candidates) else {
            continue;
        };
        if is_ambiguous(candidates) {
            continue;
        }
        let name = store.entry_name(winner);
        if !matches!(
            path_extension(name).as_str(),
            "variantmeshdefinition" | "wsmodel"
        ) {
            continue;
        }
        builder.add_asset_root(name, false)?;
        builder.drain()?;
    }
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
        if position % 32 == 0 {
            let end = tables.len().min(position + 32);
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
    let graph = builder.finish();
    let nodes: HashMap<&str, &str> = graph
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node.path.as_str()))
        .collect();
    let edges = graph
        .edges
        .iter()
        .filter_map(|edge| {
            let mode = edge.load_mode.filter(|_| edge.status == "found")?;
            let target = pack_file_path_key(nodes.get(edge.target.as_str())?);
            let source = nodes.get(edge.source.as_str())?;
            targets.contains(target.as_str()).then(|| Loader {
                target,
                source: source.to_string(),
                mode,
            })
        })
        .collect();
    let diagnostics = graph
        .diagnostics
        .iter()
        .filter(|item| item.get("code") == Some(&Value::from("INVALID_ASSET_REFERENCE")))
        .cloned()
        .collect();
    Ok((edges, graph.hit_limit, diagnostics))
}

/// The parts of a model that the loader check needs.
struct Loaded {
    path: String,
    mesh_counts: Vec<u32>,
}

/// The WS material bindings of a model that is also loaded without them.
fn ignored_bindings(
    store: &Store,
    models: &[(String, Loaded)],
    diagnostics: &mut Vec<Value>,
) -> Result<()> {
    let context = store.context;
    let targets: HashSet<&str> = models.iter().map(|(key, _)| key.as_str()).collect();
    let (edges, hit_limit, invalid) = loader_edges(store, &targets)?;
    for mut item in invalid {
        item.set("code", "INVALID_RIGID_LOADER_REFERENCE");
        diagnostics.push(item);
    }
    if hit_limit {
        diagnostics.push(diagnostic(
            "RIGID_LOADER_SCAN_LIMIT",
            "The bounded RMV2 loader scan reached its node or edge limit",
            None,
        ));
    }
    let mut by_target: HashMap<&str, Vec<&Loader>> = HashMap::new();
    for edge in &edges {
        by_target.entry(&edge.target).or_default().push(edge);
    }
    for (model_key, model) in models {
        context.cancel.check()?;
        let matching = by_target
            .get(model_key.as_str())
            .map_or(&[][..], Vec::as_slice);
        let direct: Vec<&&Loader> = matching.iter().filter(|e| e.mode == "direct").collect();
        let wsmodel: Vec<&&Loader> = matching.iter().filter(|e| e.mode == "wsmodel").collect();
        if direct.is_empty() || wsmodel.is_empty() {
            continue;
        }
        let mut valid: Vec<(String, String)> = Vec::new();
        let mut seen_valid = HashSet::new();
        let mut seen = HashSet::new();
        for ws_path in wsmodel.iter().map(|e| &e.source) {
            if !seen.insert(ws_path) {
                continue;
            }
            context.cancel.check()?;
            let checked = (|| -> Result<()> {
                let resolved = resolve_asset(&store.env, ws_path, false)?;
                let Some(winner) = resolved
                    .winner()
                    .filter(|_| resolved.status == Status::Found)
                else {
                    return Ok(());
                };
                let name = store.entry_name(winner);
                let document = inspect_wsmodel(&decode_text(&store.payload(winner)?), name);
                let Some(geometry) = document.geometry_path.filter(|path| !path.is_empty()) else {
                    return Ok(());
                };
                if pack_file_path_key(&normalize_internal_pack_path(&geometry)?) != *model_key {
                    return Ok(());
                }
                let mut counts: HashMap<String, usize> = HashMap::new();
                let pair = |lod: f64, part: f64| {
                    format!(
                        "{}:{}",
                        whmm_core::js::number_to_string(lod),
                        whmm_core::js::number_to_string(part)
                    )
                };
                for binding in &document.bindings {
                    if let (Some(lod), Some(part)) = (binding.lod_index, binding.part_index) {
                        *counts.entry(pair(lod, part)).or_default() += 1;
                    }
                }
                for binding in &document.bindings {
                    let (false, Some(lod), Some(part)) =
                        (binding.invalid, binding.lod_index, binding.part_index)
                    else {
                        continue;
                    };
                    let key = pair(lod, part);
                    let meshes = model.mesh_counts.get(lod as usize).copied();
                    if counts.get(&key) != Some(&1)
                        || lod >= model.mesh_counts.len() as f64
                        || part >= f64::from(meshes.unwrap_or(0))
                    {
                        continue;
                    }
                    let material = resolve_asset(&store.env, &binding.material_path, false)?;
                    if material.status == Status::Found
                        && seen_valid.insert((name.to_string(), key.clone()))
                    {
                        valid.push((name.to_string(), key));
                    }
                }
                Ok(())
            })();
            if let Err(error) = checked {
                if is_fatal(&error) {
                    return Err(error);
                }
            }
        }
        if valid.is_empty() {
            continue;
        }
        let mut sources: Vec<&str> = Vec::new();
        for edge in &direct {
            if sources.len() < 3 && !sources.contains(&edge.source.as_str()) {
                sources.push(&edge.source);
            }
        }
        let evidence: Vec<String> = valid
            .iter()
            .take(3)
            .map(|(path, pair)| format!("{path} lod/part {pair}"))
            .collect();
        diagnostics.push(diagnostic(
            "IGNORED_WSMODEL_BINDING",
            format!(
                "This model is loaded directly by {} and also has WS material bindings {}; WS materials do not apply in the direct load context",
                sources.join(", "),
                evidence.join(", ")
            ),
            Some(&model.path),
        ));
    }
    Ok(())
}

fn check(
    context: &Context,
    params: &Params,
    baseline: Option<&str>,
    reuse: Option<&Environment>,
) -> Result<Checked> {
    let pack = open_pack(context, params.pack_path)?;
    let baseline = baseline
        .map(|path| Ok::<_, crate::AutomationError>(open_pack(context, path)?.path().to_string()))
        .transpose()?;
    let target = canonical(pack.path());
    let excluded = baseline.as_deref().map(canonical);
    // The supporting packs, the last mention of a pack deciding its place and kind.
    let mut requested: Vec<(String, bool)> = Vec::new();
    for (paths, vanilla) in [(&params.vanilla, true), (&params.mods, false)] {
        for path in paths {
            context.cancel.check()?;
            requested.push((open_pack(context, path)?.path().to_string(), vanilla));
        }
    }
    let mut last = HashMap::new();
    for (position, (path, _)) in requested.iter().enumerate() {
        last.insert(canonical(path), position);
    }
    let mut vanilla = Vec::new();
    let mut mods = Vec::new();
    for (position, (path, is_vanilla)) in requested.iter().enumerate() {
        let key = canonical(path);
        if key == target || Some(&key) == excluded.as_ref() || last.get(&key) != Some(&position) {
            continue;
        }
        match is_vanilla {
            true => vanilla.push(path.as_str()),
            false => mods.push(path.as_str()),
        }
    }
    let named = |list: &[&str]| list.iter().map(|path| path.to_string()).collect::<Vec<_>>();
    let (named_vanilla, named_mods) = (named(&vanilla), named(&mods));
    let mut mod_packs = mods;
    mod_packs.push(pack.path());
    let environment = prepare(
        context,
        &Inputs {
            mod_packs,
            vanilla_packs: vanilla,
            game_data: params.game_data,
            with_vanilla: params.with_vanilla,
            visuals_only: false,
            reuse,
        },
    )?;
    let store = Store::new(context, environment);

    let mut diagnostics = Vec::new();
    let mut seen = HashSet::new();
    let (mut models, mut unsupported_parts, mut unresolved_textures) = (0, 0, 0);
    let mut parsed: Vec<(String, Loaded)> = Vec::new();
    let mut parsed_at: HashMap<String, usize> = HashMap::new();
    let entries = &pack.index().entries;
    let positions: Vec<usize> = (0..entries.len()).collect();
    for chunk in positions.chunks(CHUNK) {
        context.cancel.check()?;
        let checked: Vec<Result<Found>> = chunk
            .par_iter()
            .map(|&position| {
                context.cancel.check()?;
                check_entry(context, params, &pack, &store, position)
            })
            .collect();
        for (&position, found) in chunk.iter().zip(checked) {
            let found = found?;
            let name = &entries[position].name;
            match normalize_internal_pack_path(name) {
                Ok(path) => {
                    if !seen.insert(pack_file_path_key(&path)) {
                        diagnostics.push(diagnostic_with(
                            "DUPLICATE_PACKED_PATH",
                            "Packed path is duplicated after normalization",
                            "error",
                            Some(name),
                        ));
                    }
                }
                Err(error) => diagnostics.push(diagnostic_with(
                    "INVALID_PACKED_PATH",
                    error.message,
                    "error",
                    Some(name),
                )),
            }
            diagnostics.extend(found.diagnostics);
            models += found.models;
            unsupported_parts += found.unsupported_parts;
            unresolved_textures += found.unresolved_textures;
            if let Some(model) = found.model {
                let key = pack_file_path_key(&normalize_internal_pack_path(name)?);
                let loaded = Loaded {
                    path: name.clone(),
                    mesh_counts: model.lods.iter().map(|lod| lod.mesh_count).collect(),
                };
                match parsed_at.get(&key) {
                    Some(&at) => parsed[at].1 = loaded,
                    None => {
                        parsed_at.insert(key.clone(), parsed.len());
                        parsed.push((key, loaded));
                    }
                }
            }
        }
    }
    let has_wsmodel = store.env.assets.iter().any(|(_, candidates)| {
        let highest = candidates.last().map(|c| c.provider);
        candidates.iter().any(|&c| {
            Some(c.provider) == highest && store.entry_name(c).to_lowercase().ends_with(".wsmodel")
        })
    });
    if !parsed.is_empty() && has_wsmodel {
        ignored_bindings(&store, &parsed, &mut diagnostics)?;
    }

    let code_of = |item: &Value| match item.get("code") {
        Some(Value::Str(code)) => code.clone(),
        _ => String::new(),
    };
    let valid = diagnostics
        .iter()
        .all(|item| item.get("severity") != Some(&Value::from("error")));
    let complete = !diagnostics.iter().any(|item| {
        [
            "UNSUPPORTED_PAYLOAD",
            "UNSUPPORTED_TABLE_SCHEMA",
            "UNSUPPORTED_RMV2_MODEL",
            "UNSUPPORTED_RMV2_PART",
            "RIGID_LOADER_SCAN_LIMIT",
            "INVALID_RIGID_LOADER_REFERENCE",
        ]
        .contains(&code_of(item).as_str())
    });
    let mut data = super::pack::metadata(pack.index());
    data.set("rigidModelCount", models);
    data.set("unsupportedRigidPartCount", unsupported_parts);
    data.set("unresolvedRigidTextureCount", unresolved_textures);
    let providers: Vec<Value> = store
        .env
        .providers
        .iter()
        .map(|p| object!("path" => p.pack.path(), "kind" => p.kind.as_str()))
        .collect();
    data.set("textureResolutionPacks", providers);
    data.set("valid", valid);
    data.set("validationComplete", complete);
    data.set("diagnostics", diagnostics.clone());
    let environment = store.env;
    Ok(Checked {
        data,
        diagnostics,
        environment,
        baseline,
        vanilla: named_vanilla,
        mods: named_mods,
    })
}

fn part_text(item: &Value, key: &str) -> Value {
    item.get(key).cloned().unwrap_or(Value::Null)
}

fn diagnostic_key(item: &Value) -> String {
    Value::Arr(
        ["code", "severity", "path", "message"]
            .iter()
            .map(|key| part_text(item, key))
            .collect(),
    )
    .to_json()
}

/// The items of `from` that `others` does not account for, one for one.
fn unmatched(from: &[Value], others: &[Value]) -> Vec<Value> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for item in others {
        *counts.entry(diagnostic_key(item)).or_default() += 1;
    }
    from.iter()
        .filter(|item| match counts.get_mut(&diagnostic_key(item)) {
            Some(count) if *count > 0 => {
                *count -= 1;
                false
            }
            _ => true,
        })
        .cloned()
        .collect()
}

fn paged(items: &[Value], offset: usize, limit: usize) -> Value {
    let mut value = Value::Obj(Vec::new());
    page(&mut value, items.to_vec(), offset, limit);
    value
}

pub(super) fn validate(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let owned = |key: &str| -> Vec<String> {
        strings(request, key)
            .into_iter()
            .map(str::to_string)
            .collect()
    };
    // The baseline is not a supporting pack of the target.
    let params = Params {
        pack_path: text(request, "packPath"),
        vanilla: owned("vanillaPackPaths"),
        mods: owned("packPaths"),
        game_data: optional_text(request, "gameDataPath"),
        with_vanilla: flag(request, "withVanilla"),
        full_payloads: flag(request, "fullPayloads"),
    };
    let checked = check(
        context,
        &params,
        optional_text(request, "baselinePackPath"),
        None,
    )?;
    let diagnostics = checked.diagnostics;
    let mut sources = checked.environment.source_paths.clone();
    let mut data = checked.data;
    let Some(baseline_path) = checked.baseline else {
        if let Some(path) = report(context, request, &sources, &data)? {
            data.set("reportPath", path);
        }
        return Ok(Outcome { data, diagnostics });
    };
    let baseline_params = Params {
        pack_path: &baseline_path,
        vanilla: checked.vanilla,
        mods: checked.mods,
        ..params
    };
    let baseline = check(context, &baseline_params, None, Some(&checked.environment))?;
    let added = unmatched(&diagnostics, &baseline.diagnostics);
    let resolved = unmatched(&baseline.diagnostics, &diagnostics);
    let unchanged = diagnostics.len() - added.len();
    let code_of = |item: &Value| match item.get("code") {
        Some(Value::Str(code)) => code.clone(),
        _ => String::new(),
    };
    let mut codes: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    for item in &baseline.diagnostics {
        codes.entry(code_of(item)).or_default().0 += 1;
    }
    for item in &diagnostics {
        codes.entry(code_of(item)).or_default().1 += 1;
    }
    let per_code: Vec<Value> = codes
        .into_iter()
        .map(|(code, (before, after))| {
            object!(
                "code" => code,
                "before" => before,
                "after" => after,
                "delta" => after as f64 - before as f64,
            )
        })
        .collect();
    let regressed = added.iter().any(|item| {
        matches!(item.get("severity"), Some(Value::Str(s)) if s == "error" || s == "warning")
    });
    let (offset, limit) = (count(request, "offset"), count(request, "limit"));
    let comparison = |added_page: Value, resolved_page: Value| {
        object!(
            "added" => added_page,
            "resolved" => resolved_page,
            "unchanged" => unchanged,
            "perCode" => per_code.clone(),
            "regressed" => regressed,
        )
    };
    let full_page = |items: &[Value]| {
        object!(
            "total" => items.len(),
            "offset" => 0,
            "limit" => items.len().max(1),
            "items" => items.to_vec(),
            "nextOffset" => Value::Null,
            "hasMore" => false,
        )
    };
    let mut full = data.clone();
    full.set("diagnostics", diagnostics.clone());
    full.set(
        "baselineComparison",
        comparison(full_page(&added), full_page(&resolved)),
    );
    if !sources.contains(&baseline_path) {
        sources.push(baseline_path.clone());
    }
    let reported = report(context, request, &sources, &full)?;
    let added_page = paged(&added, offset, limit);
    let shown = match added_page.get("items") {
        Some(Value::Arr(items)) => items.clone(),
        _ => Vec::new(),
    };
    data.set("diagnostics", shown.clone());
    data.set(
        "baselineComparison",
        comparison(added_page, paged(&resolved, offset, limit)),
    );
    if let Some(path) = reported {
        data.set("reportPath", path);
    }
    Ok(Outcome {
        data,
        diagnostics: shown,
    })
}
