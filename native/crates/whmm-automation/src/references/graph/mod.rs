//! `ReferenceGraphBuilder` of `references.ts`: the breadth-first walk from assets and DB rows. Nodes and edges are cut
//! by the limits at the same places as in the Node tools.
mod rows;

use std::collections::{HashMap, HashSet, VecDeque};

use whmm_core::json::Json;

use super::rows::{canonical_table, diagnostic, js_text, table_logical_name, RowRef, Session};
use super::store::{is_fatal, ModelError};
use super::{resolve_asset, Candidate, Resolution, Status};
use crate::error::{AutomationError, Code, Result};
use crate::object;
use crate::ops::table::filter_table_rows;
use crate::policy::{normalize_internal_pack_path, normalize_pack_file_path, pack_file_path_key};
use crate::value::Value;

pub struct Options {
    pub recursive: bool,
    pub max_depth: usize,
    pub max_nodes: usize,
    pub max_edges: usize,
    /// Off for consumers that inspect RMV materials in a loader-aware pass.
    pub rigid_internals: bool,
    /// Off when WS materials are resolved through their LOD/part bindings.
    pub wsmodel_materials: bool,
}

impl Options {
    pub fn new(recursive: bool, max_depth: usize, max_nodes: usize, max_edges: usize) -> Self {
        Self {
            recursive,
            max_depth,
            max_nodes,
            max_edges,
            rigid_internals: true,
            wsmodel_materials: true,
        }
    }
}

pub struct Node {
    pub id: String,
    pub path: String,
    pub extension: String,
    pub coverage: &'static str,
    pub load_modes: Vec<&'static str>,
    pub source: Option<Candidate>,
    pub table: Option<String>,
    /// The node as the result holds it.
    pub value: Value,
    pub found: bool,
}

impl Node {
    fn set_coverage(&mut self, coverage: &'static str) {
        self.coverage = coverage;
        self.value.set("coverage", coverage);
    }

    fn set_unsupported(&mut self) {
        self.found = false;
        self.value.set("status", "unsupported");
        self.set_coverage("unsupportedType");
    }

    fn new(id: String, path: String, value: Value) -> Self {
        Self {
            id,
            path,
            extension: String::new(),
            coverage: "",
            load_modes: Vec::new(),
            source: None,
            table: None,
            found: false,
            value,
        }
    }
}

pub struct Edge {
    pub source: String,
    pub target: String,
    pub relationship: &'static str,
    pub load_mode: Option<&'static str>,
    pub status: &'static str,
    pub source_field: Option<String>,
    pub target_field: Option<&'static str>,
    pub location: Option<String>,
    pub conditional: Option<Value>,
    pub value: Value,
}

pub enum Root {
    Asset(String),
    Db { path: String, filters: Vec<Json> },
    Row(RowRef),
}

enum Item {
    Asset,
    Db(RowRef),
}

#[derive(Default)]
struct Details {
    source_field: Option<String>,
    location: Option<String>,
    conditional: Option<Value>,
    /// The other properties, after those above.
    rest: Vec<(&'static str, Value)>,
}

/// `pathExtension`.
pub fn path_extension(path: &str) -> String {
    let lower = path.to_lowercase();
    for known in ["xml.material", "variantmeshdefinition", "rigid_model_v2"] {
        if lower
            .strip_suffix(known)
            .is_some_and(|rest| rest.ends_with('.'))
        {
            return known.to_string();
        }
    }
    let leaf = lower.rsplit('\\').next().unwrap_or(&lower);
    leaf.rsplit_once('.')
        .filter(|(_, extension)| {
            !extension.is_empty()
                && extension
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        .map_or_else(String::new, |(_, extension)| extension.to_string())
}

fn is_walked(extension: &str) -> bool {
    matches!(
        extension,
        "variantmeshdefinition" | "wsmodel" | "xml.material" | "rigid_model_v2"
    )
}

fn status_name(status: Status) -> &'static str {
    match status {
        Status::Found => "found",
        Status::Missing => "missing",
        Status::Ambiguous => "ambiguous",
    }
}

const LIMIT_NODES: &str = "Reference graph reached maxNodes";
const LIMIT_EDGES: &str = "Reference graph reached maxEdges";

pub struct Builder<'b, 's, 'a> {
    pub session: &'b mut Session<'s, 'a>,
    options: Options,
    pub nodes: Vec<Node>,
    node_index: HashMap<String, usize>,
    pub edges: Vec<Edge>,
    pub roots: Vec<String>,
    pub diagnostics: Vec<Value>,
    /// The rows of the row nodes by node id (`environment.rowById`).
    rows: HashMap<String, RowRef>,
    queue: VecDeque<(Item, String, usize)>,
    processed: HashSet<String>,
    hit_limit: bool,
    session_diagnostics: usize,
}

pub struct Graph {
    pub roots: Vec<String>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub diagnostics: Vec<Value>,
    pub complete: bool,
    pub hit_limit: bool,
    pub coverage: Value,
    pub rows: HashMap<String, RowRef>,
}

impl<'b, 's, 'a> Builder<'b, 's, 'a> {
    pub fn new(session: &'b mut Session<'s, 'a>, options: Options) -> Self {
        let diagnostics = session.diagnostics.clone();
        let session_diagnostics = diagnostics.len();
        Self {
            session,
            options,
            nodes: Vec::new(),
            node_index: HashMap::new(),
            edges: Vec::new(),
            roots: Vec::new(),
            diagnostics,
            rows: HashMap::new(),
            queue: VecDeque::new(),
            processed: HashSet::new(),
            hit_limit: false,
            session_diagnostics,
        }
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.node_index.get(id).map(|&at| &self.nodes[at])
    }

    fn node_mut(&mut self, id: &str) -> Option<&mut Node> {
        self.node_index.get(id).map(|&at| &mut self.nodes[at])
    }

    fn has(&self, id: &str) -> bool {
        self.node_index.contains_key(id)
    }

    pub fn at_capacity(&self) -> bool {
        self.hit_limit
            || self.nodes.len() >= self.options.max_nodes
            || self.edges.len() >= self.options.max_edges
    }

    pub fn note_capacity(&mut self) {
        let message = match self.edges.len() >= self.options.max_edges {
            true => LIMIT_EDGES,
            false => LIMIT_NODES,
        };
        self.mark_limit(message);
    }

    fn mark_limit(&mut self, message: &str) {
        self.session.complete = false;
        if !self.hit_limit {
            self.hit_limit = true;
            self.diagnostics
                .push(diagnostic("REFERENCE_GRAPH_LIMIT", message, None));
        }
    }

    fn fail(&mut self, code: &str, message: impl Into<String>, path: Option<&str>) {
        self.session.complete = false;
        self.diagnostics.push(diagnostic(code, message, path));
    }

    fn add_node(&mut self, node: Node) {
        if self.node_index.contains_key(&node.id) {
            return;
        }
        if self.nodes.len() >= self.options.max_nodes {
            self.mark_limit(LIMIT_NODES);
            return;
        }
        self.node_index.insert(node.id.clone(), self.nodes.len());
        self.nodes.push(node);
    }

    fn add_edge(
        &mut self,
        source: &str,
        target: &str,
        relationship: &'static str,
        details: Details,
        load_mode: Option<&'static str>,
        status: &'static str,
    ) {
        if !self.has(source) || !self.has(target) {
            self.mark_limit(
                "Reference graph reached maxNodes before an edge endpoint could be added",
            );
            return;
        }
        if self.edges.len() >= self.options.max_edges {
            self.mark_limit(LIMIT_EDGES);
            return;
        }
        let mut value =
            object!("source" => source, "target" => target, "relationship" => relationship);
        if let Some(field) = &details.source_field {
            value.set("sourceField", field);
        }
        if let Some(location) = &details.location {
            value.set("location", location);
        }
        if let Some(conditional) = &details.conditional {
            value.set("conditional", conditional.clone());
        }
        let mut target_field = None;
        for (key, item) in details.rest {
            if key == "targetField" {
                if let Value::Str(text) = &item {
                    target_field = (text == "animated").then_some("animated");
                }
            }
            value.set(key, item);
        }
        if let Some(mode) = load_mode {
            value.set("loadMode", mode);
        }
        value.set("status", status);
        self.edges.push(Edge {
            source: source.to_string(),
            target: target.to_string(),
            relationship,
            load_mode,
            status,
            source_field: details.source_field,
            target_field,
            location: details.location,
            conditional: details.conditional,
            value,
        });
    }

    fn enqueue(&mut self, item: Item, id: &str, depth: usize) {
        if !self.options.recursive && depth > 0 {
            return;
        }
        if depth > self.options.max_depth {
            self.mark_limit("Reference graph reached maxDepth");
            return;
        }
        self.queue.push_back((item, id.to_string(), depth));
    }

    /// The node of a resolved asset path.
    fn asset_node(&self, resolved: &Resolution) -> Node {
        let store = self.session.store;
        let winner = resolved.winner();
        let id = match (resolved.status, winner) {
            (Status::Found, Some(winner)) => {
                format!("asset:{}::{}", store.pack_path(winner), resolved.key)
            }
            _ => format!("asset:unresolved::{}", resolved.key),
        };
        let mut value = object!(
            "id" => &id,
            "path" => &resolved.path,
            "type" => "asset",
            "status" => status_name(resolved.status),
        );
        let mut node = Node::new(id, resolved.path.clone(), Value::Null);
        match (resolved.status, winner) {
            (Status::Found, Some(winner)) => {
                let extension = path_extension(store.entry_name(winner));
                let coverage = match extension.as_str() {
                    "dds" => "opaqueLeaf",
                    "rigid_model_v2" | "variantmeshdefinition" | "wsmodel" | "xml.material" => {
                        "pending"
                    }
                    _ => "unsupportedType",
                };
                value.set("provider", store.pack_path(winner));
                value.set("providerKind", store.kind(winner));
                value.set("extension", &extension);
                value.set("coverage", coverage);
                let shadowed = resolved.shadowed().map(|&c| {
                    object!(
                        "packPath" => store.pack_path(c),
                        "entryPath" => store.entry_name(c),
                        "kind" => store.kind(c),
                    )
                });
                value.set("shadowedCandidates", shadowed.collect::<Vec<_>>());
                node.extension = extension;
                node.coverage = coverage;
                node.source = Some(winner);
                node.found = true;
            }
            (Status::Ambiguous, _) => {
                let candidates = resolved.candidates.iter().map(|&c| {
                    object!("packPath" => store.pack_path(c), "entryPath" => store.entry_name(c))
                });
                value.set("candidates", candidates.collect::<Vec<_>>());
            }
            _ => {}
        }
        node.value = value;
        node
    }

    fn unsupported_type(&mut self, id: &str, path: &str) {
        if let Some(node) = self.node_mut(id) {
            node.set_unsupported();
        }
        self.fail(
            "UNSUPPORTED_ASSET_TYPE",
            format!("Reference traversal does not support {path}"),
            Some(path),
        );
    }

    fn unresolved(&mut self, status: Status, path: &str) {
        let (code, what) = match status {
            Status::Missing => ("MISSING_ASSET", "No provider contains"),
            _ => ("AMBIGUOUS_ASSET", "Multiple entries provide"),
        };
        self.fail(code, format!("{what} {path}"), Some(path));
    }

    pub fn add_asset_root(&mut self, input: &str, allow_vmd_fallback: bool) -> Result<()> {
        let resolved = resolve_asset(&self.session.store.env, input, allow_vmd_fallback)?;
        let extension = resolved.winner().map_or_else(String::new, |winner| {
            path_extension(self.session.store.entry_name(winner))
        });
        let mut node = self.asset_node(&resolved);
        let id = node.id.clone();
        if extension == "rigid_model_v2" {
            node.load_modes = vec!["direct"];
            node.value.set("loadModes", Value::strings(["direct"]));
        }
        self.add_node(node);
        if self.has(&id) {
            self.roots.push(id.clone());
        }
        let found = resolved.status == Status::Found;
        if found && is_walked(&extension) && self.has(&id) {
            self.enqueue(Item::Asset, &id, 0);
        } else if found && extension == "dds" {
            // A DDS is a fully covered leaf.
        } else if found {
            // The node of this pass is changed, whether or not the graph kept it.
            self.unsupported_type(&id, &resolved.path);
        } else {
            self.session.complete = false;
            self.unresolved(resolved.status, &resolved.path);
        }
        Ok(())
    }

    fn add_asset_reference(
        &mut self,
        source: &str,
        requested: &str,
        relationship: &'static str,
        details: Details,
        depth: usize,
    ) -> Result<()> {
        let resolved = match resolve_asset(&self.session.store.env, requested, false) {
            Ok(resolved) => resolved,
            Err(error) if error.code == Code::InvalidArgument => {
                // Pack contents are untrusted data: the bad reference is kept as unsupported evidence.
                let id = format!("asset:invalid::{requested}");
                let value = object!(
                    "id" => &id,
                    "path" => requested,
                    "type" => "asset",
                    "status" => "unsupported",
                );
                self.add_node(Node::new(id.clone(), requested.to_string(), value));
                if self.has(&id) {
                    self.add_edge(source, &id, relationship, details, None, "unsupported");
                }
                let path = self.node(source).map(|node| node.path.clone());
                self.fail(
                    "INVALID_ASSET_REFERENCE",
                    format!("Invalid embedded asset reference: {}", error.message),
                    path.as_deref(),
                );
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let extension = match resolved.winner() {
            Some(winner) => path_extension(self.session.store.entry_name(winner)),
            None => path_extension(&resolved.path),
        };
        let load_mode = (extension == "rigid_model_v2").then(|| {
            match self.node(source).is_some_and(|n| n.extension == "wsmodel") {
                true => "wsmodel",
                false => "direct",
            }
        });
        let node = self.asset_node(&resolved);
        let id = node.id.clone();
        self.add_node(node);
        if let (Some(mode), Status::Found) = (load_mode, resolved.status) {
            if let Some(target) = self.node_mut(&id) {
                if !target.load_modes.contains(&mode) {
                    target.load_modes.push(mode);
                }
                let modes = Value::strings(&target.load_modes);
                target.value.set("loadModes", modes);
            }
        }
        if !self.has(&id) {
            return Ok(());
        }
        self.add_edge(
            source,
            &id,
            relationship,
            details,
            load_mode,
            status_name(resolved.status),
        );
        if resolved.status != Status::Found {
            self.session.complete = false;
            self.unresolved(resolved.status, &resolved.path);
            return Ok(());
        }
        if is_walked(&extension) {
            self.enqueue(Item::Asset, &id, depth);
        } else if extension != "dds" {
            self.unsupported_type(&id, &resolved.path);
        }
        Ok(())
    }

    fn process_asset(&mut self, id: &str, depth: usize) -> Result<()> {
        let Some(node) = self.node(id) else {
            return Ok(());
        };
        let (true, Some(source)) = (node.found, node.source) else {
            return Ok(());
        };
        let extension = node.extension.clone();
        if !is_walked(&extension) {
            return Ok(());
        }
        if extension == "rigid_model_v2" {
            if !self.options.rigid_internals {
                return Ok(());
            }
            return self.process_model(id, depth, source);
        }
        let store = self.session.store;
        let name = store.entry_name(source);
        let extraction = match store.extraction(source) {
            Ok(extraction) => extraction,
            Err(error) if is_fatal(&error) => return Err(error),
            Err(error) => {
                if let Some(node) = self.node_mut(id) {
                    node.set_coverage("unreadable");
                }
                self.fail("XML_READ_FAILED", error.message, Some(name));
                return Ok(());
            }
        };
        if let Some(error) = &extraction.error {
            if let Some(node) = self.node_mut(id) {
                node.set_coverage("unreadable");
            }
            self.fail("XML_PARSE_FAILED", error.clone(), Some(name));
            return Ok(());
        }
        if let Some(node) = self.node_mut(id) {
            node.set_coverage("supportedReferences");
        }
        for reference in &extraction.references {
            if self.hit_limit {
                break;
            }
            if extension == "wsmodel"
                && !self.options.wsmodel_materials
                && reference.extension == "xml.material"
            {
                continue;
            }
            let details = Details {
                source_field: Some(reference.source_field.clone()),
                location: Some(reference.location.clone()),
                conditional: reference.conditional.as_ref().map(|c| c.value()),
                rest: Vec::new(),
            };
            self.add_asset_reference(
                id,
                &reference.path,
                reference.relationship(),
                details,
                depth + 1,
            )?;
        }
        for reference in &extraction.unsupported {
            if self.hit_limit {
                break;
            }
            let key = pack_file_path_key(&reference.path);
            let target = format!("asset:unsupported::{key}");
            let value = object!(
                "id" => &target,
                "path" => &reference.path,
                "type" => "asset",
                "status" => "unsupported",
            );
            self.add_node(Node::new(target.clone(), reference.path.clone(), value));
            let details = Details {
                source_field: Some(reference.source_field.clone()),
                location: Some(reference.location.clone()),
                conditional: reference.conditional.as_ref().map(|c| c.value()),
                rest: Vec::new(),
            };
            self.add_edge(
                id,
                &target,
                "unsupported-reference",
                details,
                None,
                "unsupported",
            );
            self.fail(
                "UNSUPPORTED_ASSET_REFERENCE",
                format!("Unsupported referenced asset extension: {}", reference.path),
                Some(&reference.path),
            );
        }
        Ok(())
    }

    fn process_model(&mut self, id: &str, depth: usize, source: Candidate) -> Result<()> {
        let store = self.session.store;
        let name = store.entry_name(source);
        let model = match store.model(source) {
            Ok(model) => model,
            Err(ModelError::Other(error)) if is_fatal(&error) => return Err(error),
            Err(error) => {
                let (coverage, code, message) = match error {
                    ModelError::Codec(error) if error.unsupported => (
                        "unsupportedInternals",
                        "UNSUPPORTED_RMV2_MODEL",
                        error.message,
                    ),
                    ModelError::Codec(error) => ("unreadable", "INVALID_RMV2_MODEL", error.message),
                    ModelError::Other(error) => ("unreadable", "INVALID_RMV2_MODEL", error.message),
                };
                if let Some(node) = self.node_mut(id) {
                    node.set_coverage(coverage);
                }
                self.fail(code, message, Some(name));
                return Ok(());
            }
        };
        let unsupported: Vec<String> = model
            .parts()
            .filter_map(|part| {
                part.unsupported_reason.as_ref().map(|reason| {
                    format!("LOD {} part {}: {reason}", part.lod_index, part.part_index)
                })
            })
            .collect();
        if let Some(node) = self.node_mut(id) {
            node.set_coverage(match unsupported.is_empty() {
                true => "supportedRigidInternals",
                false => "unsupportedInternals",
            });
        }
        if !unsupported.is_empty() {
            self.session.complete = false;
        }
        for message in unsupported {
            self.diagnostics
                .push(diagnostic("UNSUPPORTED_RMV2_PART", message, Some(name)));
        }
        for (lod_index, parts) in &model.lods {
            self.session.check()?;
            for part in parts {
                if part.unsupported_reason.is_some() {
                    continue;
                }
                let Some(textures) = &part.textures else {
                    continue;
                };
                for (slot, texture) in textures.iter().enumerate() {
                    if texture.path.trim().is_empty() {
                        continue;
                    }
                    let optional = |value: Option<Value>| -> Value { value.unwrap_or(Value::Null) };
                    let details = Details {
                        source_field: Some(texture.type_name.unwrap_or("texturePath").to_string()),
                        location: Some(format!(
                            "lod[{lod_index}]/part[{}]/texture[{slot}]",
                            part.part_index
                        )),
                        conditional: None,
                        rest: vec![
                            ("lodIndex", (*lod_index).into()),
                            ("partIndex", part.part_index.into()),
                            ("textureSlotIndex", slot.into()),
                            ("textureTypeId", optional(texture.type_id.map(Value::from))),
                            (
                                "textureTypeName",
                                optional(texture.type_name.map(Value::from)),
                            ),
                            ("legacy", texture.legacy().into()),
                            ("materialTypeId", u32::from(part.material_type_id).into()),
                            ("materialTypeName", part.material_type_name().into()),
                        ],
                    };
                    self.add_asset_reference(
                        id,
                        &texture.path,
                        "embedded-texture",
                        details,
                        depth + 1,
                    )?;
                }
            }
        }
        Ok(())
    }

    pub fn drain(&mut self) -> Result<()> {
        while !self.hit_limit {
            let Some((item, id, depth)) = self.queue.pop_front() else {
                break;
            };
            self.session.check()?;
            if !self.processed.insert(id.clone()) {
                continue;
            }
            match item {
                Item::Asset => self.process_asset(&id, depth)?,
                Item::Db(row) => self.process_row(&id, &row, depth)?,
            }
        }
        if self.session.diagnostics.len() > self.session_diagnostics {
            self.diagnostics
                .extend_from_slice(&self.session.diagnostics[self.session_diagnostics..]);
            self.session_diagnostics = self.session.diagnostics.len();
        }
        Ok(())
    }

    fn run(&mut self, roots: &[Root]) -> Result<()> {
        for root in roots {
            if self.hit_limit {
                break;
            }
            match root {
                Root::Asset(path) => self.add_asset_root(path, true)?,
                Root::Db { path, filters } => self.add_db_root(path, filters)?,
                Root::Row(row) => self.add_row_root(row.clone()),
            }
        }
        self.drain()
    }

    /// `buildReferenceGraph`: small groups of roots go into one builder, so that shared assets stay memoized and roots
    /// cannot consume the node budget before their dependency chains are visited.
    pub fn build(mut self, roots: &[Root]) -> Result<Graph> {
        if roots.is_empty() {
            self.run(&[])?;
        }
        for group in roots.chunks(32) {
            self.run(group)?;
            if self.hit_limit {
                break;
            }
        }
        Ok(self.finish())
    }

    pub fn finish(self) -> Graph {
        let coverage = object!(
            "nodes" => self.nodes.len(),
            "edges" => self.edges.len(),
            "maxDepth" => self.options.max_depth,
            "maxNodes" => self.options.max_nodes,
            "maxEdges" => self.options.max_edges,
            "hitLimit" => self.hit_limit,
        );
        Graph {
            complete: self.session.complete && !self.hit_limit,
            roots: self.roots,
            nodes: self.nodes,
            edges: self.edges,
            diagnostics: self.diagnostics,
            rows: self.rows,
            hit_limit: self.hit_limit,
            coverage,
        }
    }
}
