//! `asset_materials` of `materials.ts`: the material bindings of each model reached from assets or a unit.
mod roots;

use std::collections::{HashMap, HashSet};

use whmm_core::json::{Json, JsonObject};
use whmm_core::rmv2::{parse_rmv2, Model, ParseOptions, Part};

use super::localization::environment_inputs;
use super::rigid::texture_value;
use super::{count, optional_text, page, report, strings, Outcome};
use crate::context::Context;
use crate::error::{AutomationError, Code, Result};
use crate::object;
use crate::policy::pack_file_path_key;
use crate::references::graph::{path_extension, Builder, Graph, Options, Root};
use crate::references::materials::{
    inspect_wsmodel, parse_ws_material, Budget, Chain, Incoming, WsMaterial, WsModel,
};
use crate::references::rows::{diagnostic, js_text, Session};
use crate::references::store::{decode_text, is_fatal, Store};
use crate::references::units::{preview, resolve_records, Query};
use crate::references::{prepare, resolve_asset, Candidate, Status};
use crate::value::Value;

use roots::*;

/// Diagnostics kept in a result.
const SHOWN: usize = 1000;
/// Node visits of all loader chains together.
const CHAIN_VISITS: usize = 100_000;

/// The items `unit_resolve` gives for the exact key.
fn unit_items(store: &Store, unit_key: &str) -> Result<Vec<Value>> {
    let mut session = Session::new(store);
    let queries = [unit_key.to_string()];
    let query = Query {
        queries: &queries,
        search_by: "key",
        contains: false,
        case_sensitive: true,
    };
    let records = resolve_records(&mut session, Some(&query), None)?;
    Ok(records.by_query[0]
        .iter()
        .take(1000)
        .map(|&index| preview(&records.items[index], 1000))
        .collect())
}

fn resolve_texture(store: &Store, path: &str) -> Result<Value> {
    if path.trim().is_empty() {
        return Ok(object!("status" => "empty", "path" => path));
    }
    let resolved = match resolve_asset(&store.env, path, false) {
        Ok(resolved) => resolved,
        // Pack contents are untrusted data: a path that names no packed file is evidence, not a failure.
        Err(error) if error.code == Code::InvalidArgument => {
            return Ok(object!("status" => "invalid", "path" => path))
        }
        Err(error) => return Err(error),
    };
    let mut value = object!(
        "status" => match resolved.status {
            Status::Found => "found",
            Status::Missing => "missing",
            Status::Ambiguous => "ambiguous",
        },
        "path" => &resolved.path,
    );
    if let Some(winner) = resolved.winner() {
        value.set("provider", store.pack_path(winner));
        value.set("providerKind", store.kind(winner));
    }
    let entry = |c: &Candidate| object!("packPath" => store.pack_path(*c), "entryPath" => store.entry_name(*c));
    if !resolved.candidates.is_empty() {
        value.set(
            "candidates",
            resolved.candidates.iter().map(entry).collect::<Vec<_>>(),
        );
    }
    let shadowed: Vec<Value> = resolved.shadowed().map(entry).collect();
    if !shadowed.is_empty() {
        value.set("shadowed", shadowed);
    }
    Ok(value)
}

struct Collected {
    items: Vec<Value>,
    diagnostics: Vec<Value>,
    complete: bool,
}

/// What a material binding of a part is taken from.
struct Loader<'g> {
    load_mode: &'static str,
    ws_path: Option<&'g str>,
    document: Option<&'g WsModel>,
}

impl Collected {
    fn fail(&mut self, code: &str, message: impl Into<String>, path: Option<&str>) {
        self.complete = false;
        self.diagnostics.push(diagnostic(code, message, path));
    }

    /// The source of a WS model part and the textures it declares.
    #[allow(clippy::too_many_arguments)]
    fn ws_binding(
        &mut self,
        store: &Store,
        loader: &Loader,
        cache: &mut HashMap<(String, String), WsMaterial>,
        lod: usize,
        part: usize,
        errors: &mut Vec<Value>,
        part_complete: &mut bool,
    ) -> Result<(Value, Vec<Value>)> {
        let ws_path = loader.ws_path.map_or(Value::Null, Value::from);
        let matches: Vec<_> = loader
            .document
            .map_or(&[][..], |document| &document.bindings)
            .iter()
            .filter(|binding| {
                binding.lod_index == Some(lod as f64) && binding.part_index == Some(part as f64)
            })
            .collect();
        let binding = match matches[..] {
            [binding] if !binding.invalid => binding,
            _ => {
                *part_complete = false;
                let code = match matches.len() > 1 {
                    true => "DUPLICATE_WSMODEL_BINDING",
                    false => "MISSING_WSMODEL_BINDING",
                };
                errors.push(diagnostic(
                    code,
                    format!(
                        "WS model does not have exactly one valid material binding for lod {lod} part {part}"
                    ),
                    loader.ws_path,
                ));
                let source = object!(
                    "kind" => "wsmodel",
                    "wsModelPath" => ws_path,
                    "status" => "unresolvedBinding",
                );
                return Ok((source, Vec::new()));
            }
        };
        let resolved = resolve_asset(&store.env, &binding.material_path, false)?;
        let winner = match (resolved.status, resolved.winner()) {
            (Status::Found, Some(winner)) => winner,
            _ => {
                *part_complete = false;
                let (code, status) = match resolved.status {
                    Status::Missing => ("MISSING_WSMODEL_MATERIAL", "missing"),
                    Status::Ambiguous => ("AMBIGUOUS_WSMODEL_MATERIAL", "ambiguous"),
                    Status::Found => ("AMBIGUOUS_WSMODEL_MATERIAL", "found"),
                };
                errors.push(diagnostic(
                    code,
                    format!("WS material {} has status {status}", binding.material_path),
                    Some(&binding.material_path),
                ));
                let source = object!(
                    "kind" => "wsmodel",
                    "wsModelPath" => ws_path,
                    "materialPath" => &binding.material_path,
                    "status" => status,
                );
                return Ok((source, Vec::new()));
            }
        };
        let name = store.entry_name(winner);
        let key = (store.pack_path(winner).to_string(), name.to_string());
        if !cache.contains_key(&key) {
            let text = decode_text(&store.payload(winner)?);
            cache.insert(key.clone(), parse_ws_material(&text, name));
        }
        let material = &cache[&key];
        self.diagnostics.extend_from_slice(&material.diagnostics);
        if !material.diagnostics.is_empty() {
            self.complete = false;
            *part_complete = false;
        }
        let mut declared = Vec::new();
        for (slot, texture) in material.textures.iter().enumerate() {
            declared.push(object!(
                "typeId" => texture.type_id.map_or(Value::Null, Value::from),
                "typeName" => &texture.type_name,
                "recognized" => texture.recognized,
                "slotName" => &texture.slot_name,
                "path" => &texture.path,
                "sourceLocation" => &texture.source_location,
                "textureSlotIndex" => slot,
                "source" => "wsmodelMaterial",
                "resolution" => resolve_texture(store, &texture.path)?,
            ));
        }
        for texture in &material.textures {
            if texture.slot_name.trim().is_empty() {
                *part_complete = false;
                errors.push(diagnostic(
                    "INVALID_WSMODEL_TEXTURE_SLOT",
                    "WS material texture slot identifier is empty",
                    Some(name),
                ));
            }
        }
        for texture in &material.textures {
            if texture.path.trim().is_empty() {
                *part_complete = false;
                errors.push(diagnostic(
                    "INVALID_WSMODEL_TEXTURE_PATH",
                    format!(
                        "WS material texture slot {} has an empty path",
                        texture.slot_name
                    ),
                    Some(name),
                ));
            }
        }
        let source = object!(
            "kind" => "wsmodel",
            "wsModelPath" => ws_path,
            "materialPath" => name,
            "materialPackPath" => store.pack_path(winner),
            "name" => &material.name,
            "shaderPath" => &material.shader_path,
            "alpha" => material.alpha,
            "parameters" => material.parameters.clone(),
            "declaredTextures" => declared.clone(),
            "effectiveTextures" => declared.clone(),
        );
        Ok((source, declared))
    }

    /// Everything about one part that does not depend on the chain it was reached by.
    #[allow(clippy::too_many_arguments)]
    fn part(
        &mut self,
        store: &Store,
        model_path: &str,
        loader: &Loader,
        cache: &mut HashMap<(String, String), WsMaterial>,
        lod: usize,
        part: &Part,
        item: &mut Value,
    ) -> Result<()> {
        let mut embedded = Vec::new();
        for (slot, texture) in part.textures.iter().flatten().enumerate() {
            let mut value = texture_value(texture);
            value.set("textureSlotIndex", slot);
            value.set("resolution", resolve_texture(store, &texture.path)?);
            embedded.push(value);
        }
        let mut errors = Vec::new();
        let mut source = object!("kind" => "embedded", "modelPath" => model_path);
        let mut effective = embedded.clone();
        let mut part_complete = part.complete();
        if !part_complete {
            errors.push(diagnostic(
                "UNSUPPORTED_RMV2_PART",
                format!(
                    "LOD {} part {}: {}",
                    part.lod_index,
                    part.part_index,
                    part.unsupported_reason
                        .as_deref()
                        .unwrap_or("unsupported layout")
                ),
                Some(model_path),
            ));
        }
        if loader.load_mode == "wsmodel" {
            (source, effective) = self.ws_binding(
                store,
                loader,
                cache,
                lod,
                part.part_index,
                &mut errors,
                &mut part_complete,
            )?;
        }
        for texture in &effective {
            let status = string(member(texture, "resolution"), "status").unwrap_or_default();
            let path = js_text(member(texture, "path"));
            if status != "found" && (loader.load_mode != "wsmodel" || !path.is_empty()) {
                part_complete = false;
                errors.push(diagnostic(
                    "UNRESOLVED_MATERIAL_TEXTURE",
                    format!("Texture {path} has status {status}"),
                    Some(model_path),
                ));
            }
        }
        if !errors.is_empty() {
            self.complete = false;
        }
        self.diagnostics.append(&mut errors);

        item.set("lodIndex", lod);
        item.set("partIndex", part.part_index);
        item.set(
            "partName",
            part.name.as_ref().map_or(Value::Null, Value::from),
        );
        item.set("partComplete", part_complete);
        if let Some(reason) = part.unsupported_reason.as_ref().filter(|r| !r.is_empty()) {
            item.set("unsupportedReason", reason);
        }
        item.set("materialTypeId", u32::from(part.material_type_id));
        item.set("materialTypeName", part.material_type_name());
        item.set(
            "vertexFormatId",
            part.vertex_format_id
                .map_or(Value::Null, |id| u32::from(id).into()),
        );
        item.set(
            "vertexFormatName",
            part.vertex_format_name.map_or(Value::Null, Value::from),
        );
        item.set("vertexCount", part.vertex_count);
        item.set("indexCount", part.index_count);
        item.set("triangleCount", part.index_count / 3);
        item.set("materialSource", source);
        item.set("embeddedTextures", embedded);
        item.set("effectiveTextures", effective);
        Ok(())
    }
}

fn visible_chain(graph: &Graph, chain: &Chain) -> Vec<Value> {
    chain
        .edges
        .iter()
        .map(|&edge| {
            let edge = &graph.edges[edge];
            let path = |id: &str| {
                chain
                    .nodes
                    .iter()
                    .map(|&node| &graph.nodes[node])
                    .find(|node| node.id == id)
                    .map_or_else(|| id.to_string(), |node| node.path.clone())
            };
            let mut value = object!(
                "from" => path(&edge.source),
                "to" => path(&edge.target),
                "relationship" => edge.relationship,
            );
            if let Some(field) = edge.source_field.as_ref().filter(|f| !f.is_empty()) {
                value.set("sourceField", field);
            }
            if let Some(field) = edge.target_field {
                value.set("targetField", field);
            }
            if let Some(location) = edge.location.as_ref().filter(|l| !l.is_empty()) {
                value.set("location", location);
            }
            if let Some(conditional) = &edge.conditional {
                value.set("conditional", conditional.clone());
            }
            if let Some(mode) = edge.load_mode {
                value.set("loadMode", mode);
            }
            value
        })
        .collect()
}

fn collect(
    store: &Store,
    graph: &Graph,
    contexts: &HashMap<String, Vec<Value>>,
    max_bindings: usize,
    mut out: Collected,
) -> Result<Collected> {
    let incoming = Incoming::new(&graph.nodes, &graph.edges, &graph.roots);
    let reached = |extension: &'static str| {
        graph
            .nodes
            .iter()
            .filter(move |node| node.table.is_none() && node.extension == extension && node.found)
    };
    let mut documents: HashMap<&str, WsModel> = HashMap::new();
    for node in reached("wsmodel") {
        store.context.cancel.check()?;
        let Some(source) = node.source else {
            out.fail(
                "WSMODEL_SOURCE_MISSING",
                format!("Could not load reached WS model {}", node.path),
                Some(&node.path),
            );
            continue;
        };
        match store.payload(source) {
            Ok(bytes) => {
                let document = inspect_wsmodel(&decode_text(&bytes), store.entry_name(source));
                if !document.diagnostics.is_empty() {
                    out.complete = false;
                    out.diagnostics.extend_from_slice(&document.diagnostics);
                }
                documents.insert(&node.id, document);
            }
            Err(error) if is_fatal(&error) => return Err(error),
            Err(error) => out.fail("WSMODEL_READ_FAILED", error.message, Some(&node.path)),
        }
    }

    let mut budget = Budget {
        remaining: CHAIN_VISITS,
        exceeded: false,
    };
    let mut issued: HashSet<String> = HashSet::new();
    let (mut binding_limit, mut chain_limit) = (false, false);
    for model_node in reached("rigid_model_v2") {
        store.context.cancel.check()?;
        let Some(source) = model_node.source else {
            continue;
        };
        let parsed: std::result::Result<Model, (&str, AutomationError)> =
            match store.payload(source) {
                Ok(bytes) => parse_rmv2(&bytes, ParseOptions::default()).map_err(|error| {
                    let code = match error.unsupported {
                        true => "UNSUPPORTED_RMV2_MODEL",
                        false => "INVALID_RMV2_MODEL",
                    };
                    (code, AutomationError::invalid(error.message))
                }),
                Err(error) if is_fatal(&error) => return Err(error),
                Err(error) => Err(("INVALID_RMV2_MODEL", error)),
            };
        let model = match parsed {
            Ok(model) => model,
            Err((code, error)) => {
                out.fail(code, error.message, Some(&model_node.path));
                continue;
            }
        };
        let raw = incoming.chains(&model_node.id, max_bindings + 1, &mut budget);
        chain_limit |= budget.exceeded;
        if raw.is_empty() {
            out.fail(
                "RIGID_MODEL_ROOT_CHAIN_MISSING",
                format!("No selected loader path reaches {}", model_node.path),
                Some(&model_node.path),
            );
            continue;
        }
        let mut chains: Vec<(&Chain, Option<&Value>)> = Vec::new();
        for chain in &raw {
            let root = chain.nodes.first().map(|&node| &graph.nodes[node]);
            let found = root.and_then(|root| contexts.get(&pack_file_path_key(&root.path)));
            match found.filter(|found| !found.is_empty()) {
                Some(found) => {
                    for context in found {
                        if chains.len() > max_bindings {
                            break;
                        }
                        chains.push((chain, Some(context)));
                    }
                }
                None => chains.push((chain, None)),
            }
            if chains.len() > max_bindings {
                break;
            }
        }
        binding_limit |= raw.len() > max_bindings || chains.len() > max_bindings;
        chains.truncate(max_bindings);

        let mut cache = HashMap::new();
        for (chain, root_context) in chains {
            store.context.cancel.check()?;
            let last = chain
                .edges
                .iter()
                .rev()
                .map(|&edge| &graph.edges[edge])
                .find(|edge| edge.target == model_node.id && edge.load_mode.is_some());
            let load_mode = last.and_then(|edge| edge.load_mode).unwrap_or("direct");
            let ws_node = last.filter(|_| load_mode == "wsmodel").and_then(|edge| {
                incoming
                    .node_index
                    .get(edge.source.as_str())
                    .map(|&node| &graph.nodes[node])
            });
            let loader = Loader {
                load_mode,
                ws_path: ws_node.map(|node| node.path.as_str()),
                document: ws_node.and_then(|node| documents.get(node.id.as_str())),
            };
            if let (Some(document), Some(ws_node)) = (loader.document, ws_node) {
                check_document(&mut out, &mut issued, document, ws_node, model_node, &model);
            }
            for lod in &model.lods {
                for part in &lod.parts {
                    if out.items.len() >= max_bindings {
                        binding_limit = true;
                        break;
                    }
                    store.context.cancel.check()?;
                    let root = chain
                        .nodes
                        .first()
                        .map_or(&model_node.path, |&node| &graph.nodes[node].path);
                    let mut item = object!("root" => root);
                    if let Some(context) = root_context {
                        item.set("rootContext", context.clone());
                    }
                    item.set("loadMode", load_mode);
                    item.set("loaderChain", visible_chain(graph, chain));
                    item.set(
                        "conditional",
                        chain
                            .edges
                            .iter()
                            .filter_map(|&edge| graph.edges[edge].conditional.clone())
                            .collect::<Vec<_>>(),
                    );
                    item.set(
                        "model",
                        object!(
                            "path" => &model_node.path,
                            "packPath" => store.pack_path(source),
                            "version" => u32::from(model.version),
                            "skeletonName" => &model.skeleton_name,
                            "validationComplete" => model.validation_complete,
                        ),
                    );
                    out.part(
                        store,
                        &model_node.path,
                        &loader,
                        &mut cache,
                        lod.lod_index,
                        part,
                        &mut item,
                    )?;
                    out.items.push(item);
                }
                if binding_limit {
                    break;
                }
            }
            if binding_limit || chain_limit {
                break;
            }
        }
        if binding_limit || chain_limit {
            break;
        }
    }
    if binding_limit {
        out.fail(
            "ASSET_MATERIALS_BINDING_LIMIT",
            format!("Asset material results reached maxBindings={max_bindings}"),
            None,
        );
    }
    if chain_limit {
        out.fail(
            "ASSET_MATERIALS_CHAIN_LIMIT",
            "Loader-chain reconstruction reached its 100000-visit safety limit",
            None,
        );
    }
    Ok(out)
}

/// What is wrong with a WS model's bindings for the model it is loading, reported once.
fn check_document(
    out: &mut Collected,
    issued: &mut HashSet<String>,
    document: &WsModel,
    ws_node: &crate::references::graph::Node,
    model_node: &crate::references::graph::Node,
    model: &Model,
) {
    let mut once = |out: &mut Collected, key: String, code: &str, message: String| {
        out.complete = false;
        if issued.insert(format!("{}:{key}", ws_node.id)) {
            out.diagnostics
                .push(diagnostic(code, message, Some(&ws_node.path)));
        }
    };
    if let Some(geometry) = &document.geometry_path {
        if pack_file_path_key(geometry) != pack_file_path_key(&model_node.path) {
            once(
                out,
                format!("geometry:{}", model_node.id),
                "WSMODEL_GEOMETRY_MISMATCH",
                format!("WS geometry {geometry} does not bind {}", model_node.path),
            );
        }
    }
    let number = |value: f64| Value::Num(value).to_json();
    let mut pairs: Vec<(String, usize)> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    for binding in &document.bindings {
        let (Some(lod), Some(part)) = (binding.lod_index, binding.part_index) else {
            continue;
        };
        let key = format!("{}:{}", number(lod), number(part));
        let position = *positions.entry(key.clone()).or_insert_with(|| {
            pairs.push((key, 0));
            pairs.len() - 1
        });
        pairs[position].1 += 1;
    }
    for (key, count) in pairs.into_iter().filter(|(_, count)| *count > 1) {
        once(
            out,
            format!("duplicate:{key}"),
            "DUPLICATE_WSMODEL_BINDING",
            format!("WS model has {count} material bindings for lod/part {key}"),
        );
    }
    for binding in &document.bindings {
        let outside = match (binding.lod_index, binding.part_index) {
            (Some(lod), Some(part)) => {
                lod >= model.lods.len() as f64
                    || part >= f64::from(model.lods[lod as usize].mesh_count)
            }
            _ => true,
        };
        if outside {
            once(
                out,
                format!("index:{}", binding.location),
                "INVALID_WSMODEL_BINDING_INDEX",
                format!(
                    "WS material binding {} is outside the referenced geometry",
                    binding.location
                ),
            );
        }
    }
}

pub(super) fn materials(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let store = Store::new(context, prepare(context, &environment_inputs(request))?);
    let mut roots = Roots::default();
    if matches!(request.get("assetPaths"), Some(Json::Arr(_))) {
        for path in strings(request, "assetPaths") {
            if !matches!(
                path_extension(path).as_str(),
                "rigid_model_v2" | "wsmodel" | "variantmeshdefinition"
            ) {
                return Err(AutomationError::invalid(format!(
                    "asset_materials root must be an RMV2, WSModel, or variant mesh definition: {path}"
                )));
            }
            roots.add(path, object!("kind" => "assetPath", "rootPath" => path));
        }
    }

    let unit_key = optional_text(request, "unitKey");
    let mut unit_complete = true;
    let mut unit_diagnostics = Vec::new();
    let mut unit_item_count = 0;
    if let Some(unit_key) = unit_key {
        // Only the visual roots matter here, not the rest of what unit_resolve checks.
        let items = unit_items(&store, unit_key)?;
        unit_item_count = items.len();
        if items.is_empty() {
            unit_complete = false;
            unit_diagnostics.push(diagnostic(
                "UNIT_ROOT_NOT_FOUND",
                format!("No exact unit key matched {unit_key}"),
                None,
            ));
        }
        for item in &items {
            context.cancel.check()?;
            for issue in items_of(member(member(item, "optimization"), "issues")) {
                let code = string(issue, "code").unwrap_or_default();
                if !is_visual_issue(code) {
                    continue;
                }
                unit_complete = false;
                let message = match member(issue, "message") {
                    Value::Null | Value::Undefined => {
                        "Selected unit visual did not resolve".to_string()
                    }
                    other => js_text(other),
                };
                unit_diagnostics.push(diagnostic(code, message, Some(unit_key)));
            }
            add_unit_roots(&mut roots, unit_key, item);
        }
        if !items.is_empty() && roots.roots.is_empty() {
            unit_complete = false;
            unit_diagnostics.push(diagnostic(
                "UNIT_VISUAL_ROOTS_MISSING",
                format!("No resolvable visual roots were found for unit {unit_key}"),
                Some(unit_key),
            ));
        }
    }

    let mut options = Options::new(
        true,
        count(request, "maxDepth"),
        count(request, "maxNodes"),
        count(request, "maxEdges"),
    );
    options.rigid_internals = false;
    options.wsmodel_materials = false;
    let graph_roots: Vec<Root> = roots.roots.iter().cloned().map(Root::Asset).collect();
    let mut session = Session::new(&store);
    let mut graph = Builder::new(&mut session, options).build(&graph_roots)?;
    let mut diagnostics = unit_diagnostics;
    diagnostics.append(&mut graph.diagnostics);
    let collected = Collected {
        items: Vec::new(),
        diagnostics,
        complete: graph.complete && unit_complete,
    };
    let Collected {
        items,
        diagnostics,
        complete,
    } = collect(
        &store,
        &graph,
        &roots.contexts,
        count(request, "maxBindings"),
        collected,
    )?;

    let root_values: Vec<Value> = roots
        .roots
        .iter()
        .map(|path| object!("type" => "asset", "path" => path))
        .collect();
    let unit_value = unit_key.map_or(Value::Undefined, Value::from);
    let mut reported = None;
    if optional_text(request, "reportPath").is_some() {
        let full = object!(
            "roots" => root_values.clone(),
            "unitKey" => unit_value.clone(),
            "unitItemCount" => unit_item_count,
            "complete" => complete,
            "total" => items.len(),
            "items" => items.clone(),
            "coverage" => graph.coverage.clone(),
            "diagnostics" => diagnostics.clone(),
        );
        reported = report(context, request, &store.env.source_paths, &full)?;
    }
    let shown: Vec<Value> = diagnostics.iter().take(SHOWN).cloned().collect();
    let mut data = object!(
        "roots" => root_values,
        "unitKey" => unit_value,
        "complete" => complete,
    );
    page(
        &mut data,
        items,
        count(request, "offset"),
        count(request, "limit"),
    );
    data.set("coverage", graph.coverage.clone());
    data.set("diagnosticsTotal", diagnostics.len());
    data.set("diagnostics", shown.clone());
    if let Some(path) = reported {
        data.set("reportPath", path);
    }
    Ok(Outcome {
        data,
        diagnostics: shown,
    })
}
